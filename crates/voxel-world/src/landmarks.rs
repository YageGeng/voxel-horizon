//! Rebuild sparse, above-ground structures from the same snapshots used by saves.
//! A local world and the server derive them here. Remote worlds only install replacements.
use crate::{
    ChunkData, ChunkEdited, ChunkMap, ChunkPlanner, DistantTile, EditedChunks,
    Generator, TaskOutcome, WorldSave,
};
use bevy::{
    ecs::system::SystemParam,
    prelude::*,
    tasks::{Task, futures::check_ready},
};
use indexmap::IndexSet;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque},
    sync::Arc,
};
use typed_builder::TypedBuilder;
use voxel_assets::Blocks;
use voxel_block::{BlockId, BlockRegistry, Face};
use voxel_chunk::{CellEdit, Chunk, ChunkPos, LandmarkCell};

/// A snapshot carries distinct content and mesh revisions. An adjacent edit can
/// expose a seam without changing the payload that a peer already received.
pub struct Landmark {
    pub cells: Arc<[LandmarkCell]>,
    revision: u64,
    mesh_revision: u64,
}

/// Ordered replacements shared by network replication and the local horizon.
#[derive(Default, Resource)]
pub struct Landmarks {
    chunks: HashMap<ChunkPos, Landmark>,
    revision: u64,
    changes: VecDeque<ChunkPos>,
}

/// A peer needs the full horizon. A renderer also needs adjacent occupancy
/// changes for face culling, within the selected quality profile's radius.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct LandmarkWindow {
    center: IVec2,
    radius_squared: u64,
    seams: bool,
}

impl LandmarkWindow {
    /// Include both corners of partially intersected columns at the maximum horizon.
    pub fn peer(center: IVec2) -> Self {
        Self {
            center,
            radius_squared: u64::from(Landmarks::RADIUS.cast_unsigned()).pow(2),
            seams: false,
        }
    }

    /// Keep the same one-and-a-half-column margin as the near terrain transition.
    pub fn horizon(center: IVec2, blocks: u32) -> Self {
        let edge = Chunk::SIZE.cast_unsigned();
        Self {
            center,
            radius_squared: (2 * u64::from(blocks / edge) + 3).pow(2) / 4,
            seams: true,
        }
    }

    /// Widen before squaring so opposite signed world edges remain far apart.
    fn distance_squared(self, pos: ChunkPos) -> u64 {
        u64::from(pos.0.x.abs_diff(self.center.x)).pow(2)
            + u64::from(pos.0.z.abs_diff(self.center.y)).pow(2)
    }

    /// Select the revision a consumer will actually publish.
    fn revision(self, chunk: &Landmark) -> u64 {
        if self.seams {
            chunk.mesh_revision
        } else {
            chunk.revision
        }
    }
}

/// Only numeric revisions and chunk keys are retained. Even a weak slice
/// reference would keep an obsolete allocation alive during backpressure.
#[derive(Default)]
pub struct LandmarkCursor {
    stamp: Option<(LandmarkWindow, u64)>,
    accepted: HashMap<ChunkPos, u64>,
    // False sorts first so a demolition always precedes new geometry.
    pending: BTreeSet<(bool, u64, ChunkPos)>,
}

impl LandmarkCursor {
    /// Enqueue only the latest state of this position, even if an earlier send stalled.
    fn schedule(
        &mut self,
        source: &Landmarks,
        window: LandmarkWindow,
        pos: ChunkPos,
    ) {
        let distance = window.distance_squared(pos);
        let current = source
            .chunks
            .get(&pos)
            .filter(|_| distance <= window.radius_squared);
        let previous = self.accepted.get(&pos).copied();
        // Cancel the opposite operation, including an unsent add followed
        // by demolition, then compare against the last acknowledged revision.
        self.pending.remove(&(current.is_none(), distance, pos));
        if current.map(|chunk| window.revision(chunk)) != previous {
            self.pending.insert((current.is_some(), distance, pos));
        }
    }

    /// A waiting replacement must suppress an obsolete worker completion.
    pub fn pending(&self, pos: ChunkPos) -> bool {
        self.stamp.is_some_and(|(window, _)| {
            self.pending
                .contains(&(true, window.distance_squared(pos), pos))
        })
    }
}

impl Landmarks {
    pub const RADIUS: i32 = 2048 / Chunk::SIZE + 2;
    /// Bound memory even if a peer stops polling. Older cursors rebuild once on return.
    const HISTORY: usize = 4096;

    /// Read immutable silhouettes without retaining authoritative voxel snapshots.
    pub fn chunks(&self) -> &HashMap<ChunkPos, Landmark> {
        &self.chunks
    }

    /// Skip all scans while the previous interest is fully delivered.
    pub fn settled(
        &self,
        cursor: &LandmarkCursor,
        window: LandmarkWindow,
    ) -> bool {
        cursor.stamp == Some((window, self.revision))
            && cursor.pending.is_empty()
    }

    /// Reconcile only edited keys for a stationary consumer, then resume the ordered
    /// backlog. A false return leaves the first unaccepted change ready for retry.
    pub fn diff(
        &self,
        cursor: &mut LandmarkCursor,
        window: LandmarkWindow,
        mut publish: impl FnMut(ChunkPos, Option<&Arc<[LandmarkCell]>>) -> bool,
    ) {
        if cursor.stamp != Some((window, self.revision)) {
            let missed = cursor.stamp.and_then(|(previous, revision)| {
                (previous == window)
                    .then_some(self.revision.wrapping_sub(revision))
            });
            if let Some(count) =
                missed.filter(|&n| n <= self.changes.len() as u64)
            {
                for &pos in self.changes.iter().rev().take(count as usize) {
                    cursor.schedule(self, window, pos);
                    if window.seams {
                        for side in Face::ALL {
                            cursor.schedule(
                                self,
                                window,
                                ChunkPos(pos.0 + side.normal()),
                            );
                        }
                    }
                }
            } else {
                // Recenter once, including partial deliveries from a previous window.
                cursor.pending.clear();
                for &pos in cursor.accepted.keys() {
                    let d = window.distance_squared(pos);
                    if d > window.radius_squared
                        || !self.chunks.contains_key(&pos)
                    {
                        cursor.pending.insert((false, d, pos));
                    }
                }
                for &pos in self.chunks.keys() {
                    cursor.schedule(self, window, pos);
                }
            }
            cursor.stamp = Some((window, self.revision));
        }
        while let Some(&(present, _, pos)) = cursor.pending.first() {
            let chunk = self.chunks.get(&pos).filter(|_| present);
            if !publish(pos, chunk.map(|value| &value.cells)) {
                break;
            }
            cursor.pending.pop_first();
            if let Some(chunk) = chunk {
                cursor.accepted.insert(pos, window.revision(chunk));
            } else {
                cursor.accepted.remove(&pos);
            }
        }
    }

    /// Publish a replacement or tombstone, invalidating only the six touching meshes.
    pub fn replace(&mut self, pos: ChunkPos, cells: Vec<LandmarkCell>) {
        if self.chunks.get(&pos).map_or(&[][..], |c| &c.cells) == cells {
            return;
        }
        self.revision = self.revision.wrapping_add(1);
        if self.changes.len() == Self::HISTORY {
            self.changes.pop_front();
        }
        self.changes.push_back(pos);
        if cells.is_empty() {
            self.chunks.remove(&pos);
        } else {
            self.chunks.insert(
                pos,
                Landmark {
                    cells: cells.into(),
                    revision: self.revision,
                    mesh_revision: self.revision,
                },
            );
        }
        for side in Face::ALL {
            if let Some(neighbor) =
                self.chunks.get_mut(&ChunkPos(pos.0 + side.normal()))
            {
                neighbor.mesh_revision = self.revision;
            }
        }
    }
}

/// Compare one immutable snapshot against its seed on a worker, never on a fixed tick.
struct Survey<'a> {
    generator: &'a Generator,
    registry: &'a BlockRegistry,
}

impl Survey<'_> {
    /// Preserve occupancy and lamp positions separately, quantizing only their material palette.
    fn measure(&self, pos: ChunkPos, chunk: &Chunk) -> Vec<LandmarkCell> {
        let mut cells = BTreeMap::new();
        let mut baseline = None;
        let mut heights = [None; (Chunk::SIZE * Chunk::SIZE) as usize];
        let emissions = self.registry.emissions();
        chunk.for_each_matching(
            |id| self.registry.state(id).solid || emissions.level(id) != 0,
            |local, id| {
                let world = pos.origin() + local.as_ivec3();
                let column = local.index() % heights.len();
                let top = heights
                    .get_mut(column)
                    .expect("local column")
                    .get_or_insert_with(|| {
                        self.generator.surface_at(world.x, world.z).top()
                    });
                if world.y <= *top {
                    return;
                }
                // Underground-only edits never need to generate a full baseline.
                // Natural trees and connected variants in an edited slice are not buildings.
                let natural = baseline
                    .get_or_insert_with(|| self.generator.generate(pos));
                if self.registry.same_block(natural.get(local), id) {
                    return;
                }
                let (index, bit) = local.landmark_address();
                let cell = cells
                    .entry(index)
                    .or_insert_with(|| LandmarkCell { index, ..default() });
                if self.registry.state(id).solid {
                    // Prefer non-emitting wall material for the surrounding window frame.
                    if cell.solids.bits == 0
                        || emissions.level(cell.solids.state)
                            > emissions.level(id)
                    {
                        cell.solids.state = id;
                    }
                    cell.solids.bits |= bit;
                }
                if emissions.level(id) != 0 {
                    if emissions.level(id) > emissions.level(cell.lights.state)
                    {
                        cell.lights.state = id;
                    }
                    cell.lights.bits |= bit;
                }
            },
        );
        cells.into_values().collect()
    }
}

/// Keep only positions for edits outside all players' horizon windows. Each
/// eight-column zone can be revisited without retaining stale masks or meshes.
#[derive(Default)]
struct SurveyZones {
    dormant: HashMap<IVec2, HashSet<ChunkPos>>,
    centers: Vec<IVec2>,
}

impl SurveyZones {
    const EDGE: i32 = DistantTile::SIZE / Chunk::SIZE;
    const REACH: i32 = (Landmarks::RADIUS + Self::EDGE - 1) / Self::EDGE;

    /// Rebuild the union only on a horizontal zone crossing or a new save.
    fn moved(&mut self, sources: &LandmarkSources<'_, '_>) -> bool {
        let zone = |p: ChunkPos| p.0.xz().div_euclid(IVec2::splat(Self::EDGE));
        let new_save = sources.save.as_ref().filter(|save| save.is_added());
        if let Some(save) = new_save {
            for pos in save.saved_positions() {
                self.dormant.entry(zone(pos)).or_default().insert(pos);
            }
        }
        let centers = sources.planner.anchors.iter().map(|v| zone(v.center));
        if new_save.is_none()
            && centers.clone().eq(self.centers.iter().copied())
        {
            return false;
        }
        self.centers.clear();
        self.centers.extend(centers);
        true
    }

    /// Keep a position if any anchor still needs it, otherwise defer a fresh
    /// survey until re-entry. A running job and a visible revision can share a key.
    fn retain(&mut self, pos: ChunkPos) -> bool {
        let zone = pos.0.xz().div_euclid(IVec2::splat(Self::EDGE));
        if self
            .centers
            .iter()
            .any(|&center| (center - zone).abs().max_element() <= Self::REACH)
        {
            return true;
        }
        self.dormant.entry(zone).or_default().insert(pos);
        false
    }

    /// Restore nearest zones first. The queue pops from its back so that live
    /// changes can take precedence over a large backlog of saved edits.
    fn admit(&mut self, queue: &mut IndexSet<ChunkPos>) {
        if self.dormant.is_empty() {
            return;
        }
        for &center in &self.centers {
            for ring in (0..=Self::REACH).rev() {
                for z in -ring..=ring {
                    let stride = if z.abs() == ring { 1 } else { 2 * ring };
                    for x in
                        (-ring..=ring).step_by(stride.cast_unsigned() as usize)
                    {
                        if let Some(positions) =
                            self.dormant.remove(&(center + IVec2::new(x, z)))
                        {
                            queue.extend(positions);
                        }
                    }
                }
            }
        }
    }
}

/// Jobs hold immutable snapshots only while running, including across unloads.
#[derive(Resource, Default)]
pub struct LandmarkJobs {
    zones: SurveyZones,
    queue: IndexSet<ChunkPos>,
    running: HashMap<ChunkPos, Task<TaskOutcome<Vec<LandmarkCell>>>>,
}

/// Select the most recent authoritative source after the unload and restore phases.
#[derive(SystemParam, TypedBuilder)]
pub(crate) struct LandmarkSources<'w, 's> {
    map: Res<'w, ChunkMap>,
    loaded: Query<'w, 's, &'static ChunkData>,
    cache: Res<'w, EditedChunks>,
    #[builder(default)]
    save: Option<Res<'w, WorldSave>>,
    generator: Res<'w, Generator>,
    blocks: Res<'w, Blocks>,
    planner: Res<'w, ChunkPlanner>,
}

impl LandmarkSources<'_, '_> {
    /// Prefer live blocks, then the unsaved unload cache, and finally the checkpoint.
    fn start(&self, pos: ChunkPos) -> Task<TaskOutcome<Vec<LandmarkCell>>> {
        let snapshot = self
            .map
            .0
            .get(&pos)
            .and_then(|&entity| self.loaded.get(entity).ok())
            .map(|data| &data.0)
            .or_else(|| self.cache.0.get(&pos))
            .map(Arc::clone);
        let disk = self
            .save
            .as_ref()
            .filter(|save| snapshot.is_none() && save.has(pos))
            .map(|save| save.chunk_reader(pos));
        let registry = Arc::clone(&self.blocks.0);
        let generator = Generator(Arc::clone(&self.generator.0));
        TaskOutcome::spawn(tracing::debug_span!("landmark"), move || {
            let data = snapshot.or_else(|| {
                disk.and_then(|read| match read() {
                    // The indexed reader now reports a missing edit as a failure too.
                    Ok(chunk) => Some(Arc::new(chunk)),
                    Err(error) => {
                        tracing::warn!(
                            "cannot read landmark chunk {:?}: {}",
                            pos.0,
                            error
                        );
                        None
                    },
                })
            });
            data.map_or_else(Vec::new, |data| {
                Survey {
                    generator: &generator,
                    registry: &registry,
                }
                .measure(pos, &data)
            })
        })
    }
}

impl LandmarkJobs {
    const MAX_RUNNING: usize = 2;

    /// Capture tools can wait for all admitted edits and saves, including empty results.
    pub fn is_idle(&self) -> bool {
        self.queue.is_empty() && self.running.is_empty()
    }

    /// Coalesce committed edits before polling workers. Dropping an old task also
    /// invalidates completed-but-unread results from a save or an earlier edit.
    pub(crate) fn update(
        mut jobs: ResMut<'_, Self>,
        mut landmarks: ResMut<'_, Landmarks>,
        mut changes: MessageReader<'_, '_, ChunkEdited>,
        sources: LandmarkSources<'_, '_>,
    ) {
        let Self {
            zones,
            queue,
            running,
        } = &mut *jobs;
        if zones.moved(&sources) {
            // Dropping a survey also cancels a stale read after long-distance travel.
            queue.retain(|&pos| zones.retain(pos));
            running.retain(|&pos, _| zones.retain(pos));
            // Eviction is also a removal for stationary observers and seam neighbors.
            let departed: Vec<_> = landmarks
                .chunks
                .keys()
                .copied()
                .filter(|&pos| !zones.retain(pos))
                .collect();
            for pos in departed {
                landmarks.replace(pos, Vec::new());
            }
            zones.admit(queue);
        }
        for change in changes.read() {
            let pos = change.pos;
            // Streams and plants cannot create new landmarks. A write of air or
            // fluid can still remove the last existing light or structural block.
            let adds_block = |&(_, edit): &(_, CellEdit)| match edit {
                CellEdit::Set(id) if id != BlockId::AIR => {
                    sources.blocks.0.state(id).solid
                        || sources.blocks.0.emissions().level(id) != 0
                },
                _ => false,
            };
            if !landmarks.chunks.contains_key(&pos)
                && !running.contains_key(&pos)
                && !change.edits.iter().any(adds_block)
            {
                continue;
            }
            running.remove(&pos);
            // Live changes take priority over a long backlog of saved zones.
            queue.swap_remove(&pos);
            if zones.retain(pos) {
                queue.insert(pos);
            }
        }
        running.retain(|&pos, job| {
            let Some(done) = check_ready(job) else {
                return true;
            };
            match done.value {
                Ok(cells) => landmarks.replace(pos, cells),
                Err(error) => tracing::warn!(
                    "landmark build failed for {:?}: {}",
                    pos.0,
                    error
                ),
            }
            false
        });
        // Keep restoration bounded even on a densely edited multiplayer world.
        while running.len() < Self::MAX_RUNNING {
            let Some(pos) = queue.pop() else {
                break;
            };
            running.entry(pos).or_insert_with(|| sources.start(pos));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use voxel_chunk::LandmarkMask;

    /// One small visible change identifies each revision without registering content assets.
    fn wall(state: u16) -> Vec<LandmarkCell> {
        vec![LandmarkCell {
            index: 0,
            solids: LandmarkMask {
                bits: 1,
                state: BlockId(state),
            },
            lights: default(),
        }]
    }

    /// A stationary peer must resume its ordered backlog, including failed first sends.
    #[test]
    fn cursor_coalesces_unsent_revisions_and_prioritizes_removals() {
        let mut source = Landmarks::default();
        let mut cursor = LandmarkCursor::default();
        let window = LandmarkWindow::peer(IVec2::ZERO);
        let pos = |x| ChunkPos(IVec3::X * x);
        for x in (1..=10).rev() {
            source.replace(pos(x), wall(1));
        }
        let mut sent = Vec::new();
        source.diff(&mut cursor, window, |key, _| {
            if sent.len() == 4 {
                return false;
            }
            sent.push(key.0.x);
            true
        });
        assert_eq!(sent, [1, 2, 3, 4]);
        assert!(!source.settled(&cursor, window));
        source.replace(pos(1), wall(1));
        source.replace(pos(2), Vec::new());
        source.replace(pos(5), Vec::new());
        source.replace(pos(6), wall(2));
        source.replace(pos(6), wall(3));
        source.replace(pos(200), wall(9));
        let mut changes = Vec::new();
        source.diff(&mut cursor, window, |key, cells| {
            changes.push((key.0.x, cells.map(|c| c[0].solids.state.0)));
            true
        });
        assert_eq!(
            changes,
            [
                (2, None),
                (6, Some(3)),
                (7, Some(1)),
                (8, Some(1)),
                (9, Some(1)),
                (10, Some(1))
            ]
        );
        assert!(source.settled(&cursor, window));
        // An interrupted teleport must not assume the return window was delivered.
        source.diff(
            &mut cursor,
            LandmarkWindow::peer(IVec2::X * 200),
            |_, _| false,
        );
        source.diff(&mut cursor, window, |_, _| {
            unreachable!("no removal was sent")
        });
        assert!(source.settled(&cursor, window));
    }

    /// Changes on a shared face invalidate both meshes but only one wire snapshot.
    #[test]
    fn seam_invalidation_and_history_overflow_preserve_delivery() {
        let mut source = Landmarks::default();
        let a = ChunkPos::default();
        let b = ChunkPos(IVec3::NEG_Y);
        let peer = LandmarkWindow::peer(IVec2::ZERO);
        let view = LandmarkWindow::horizon(IVec2::ZERO, 2048);
        let mut wire = LandmarkCursor::default();
        let mut scene = LandmarkCursor::default();
        source.replace(a, wall(1));
        source.replace(b, wall(2));
        source.diff(&mut wire, peer, |_, _| true);
        source.diff(&mut scene, view, |_, _| true);
        source.replace(b, Vec::new());
        let mut changed = Vec::new();
        source.diff(&mut wire, peer, |pos, _| {
            changed.push(pos);
            true
        });
        assert_eq!(changed, [b]);
        changed.clear();
        source.diff(&mut scene, view, |pos, _| {
            changed.push(pos);
            true
        });
        assert_eq!(changed, [b, a]);
        source.replace(a, wall(3));
        // Lose the intervening entry from the journal while this peer cannot poll.
        for i in 0..Landmarks::HISTORY {
            source.replace(ChunkPos(IVec3::X * 200), wall(1 + (i % 2) as u16));
        }
        changed.clear();
        source.diff(&mut wire, peer, |pos, _| {
            changed.push(pos);
            true
        });
        assert_eq!(changed, [a]);
        assert!(source.settled(&wire, peer));
    }
}
