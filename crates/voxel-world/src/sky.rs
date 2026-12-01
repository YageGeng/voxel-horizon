//! World-owned daylight thresholds, synchronized with chunk arrivals and block edits.

use std::{
    collections::{BTreeSet, HashMap, HashSet},
    sync::Arc,
    time::{Duration, Instant},
};

use bevy::{ecs::entity::EntityHashSet, prelude::*};
use voxel_assets::Blocks;
use voxel_block::{BlockDef, BlockRegistry};
use voxel_chunk::{
    Chunk, ChunkPos, SkyBake, SkyHeights, SkyNeighborhood, SkyScan,
};

use crate::{ChunkCoord, ChunkData, ChunkMap, ChunkPlanner};

/// Complete nearby columns first when many cached stacks arrive together.
#[derive(Default)]
struct PendingColumns {
    active: Option<(IVec2, SkyBake)>,
    anchor: IVec2,
    keys: BTreeSet<(u64, i32, i32)>,
}

impl PendingColumns {
    /// A horizontal distance key remains valid until the anchor crosses a column boundary.
    fn insert(&mut self, x: i32, z: i32) {
        let dx = u64::from(x.abs_diff(self.anchor.x));
        let dz = u64::from(z.abs_diff(self.anchor.y));
        self.keys.insert((dx * dx + dz * dz, x, z));
    }

    /// Reorders unfinished work after traversal or teleportation.
    fn recenter(&mut self, anchor: IVec2) {
        if self.anchor != anchor {
            self.anchor = anchor;
            for (_, x, z) in std::mem::take(&mut self.keys) {
                self.insert(x, z);
            }
        }
    }
}

/// Complete horizontal stacks only. Workers retain their original maps through copy-on-write.
#[derive(Default, Resource)]
pub(crate) struct SkyColumns {
    ready: HashMap<IVec2, Arc<SkyHeights>>,
    meshable: HashSet<IVec2>,
    pending: PendingColumns,
}

impl SkyColumns {
    /// Builds a scanner only after every vertical layer is loaded, in deterministic bottom-up order.
    fn scan<'a>(
        key: IVec2,
        map: &ChunkMap,
        chunks: &'a Query<'_, '_, &ChunkData>,
        registry: &'a BlockRegistry,
    ) -> Option<SkyScan<'a>> {
        let layer_at = |y| {
            let pos = ChunkPos(IVec3::new(key.x, y, key.y));
            Some(chunks.get(*map.0.get(&pos)?).ok()?.0.as_ref())
        };
        let mut layers = [layer_at(ChunkPos::MIN_Y)?; SkyScan::LAYERS];
        for (layer, y) in layers
            .iter_mut()
            .skip(1)
            .zip(ChunkPos::MIN_Y + 1..ChunkPos::MAX_Y)
        {
            *layer = layer_at(y)?;
        }
        Some(SkyScan { layers, registry })
    }

    /// Publishes a stack after generation or restoration, independent of layer arrival order.
    pub(crate) fn initialize(
        mut columns: ResMut<'_, Self>,
        added: Query<'_, '_, &ChunkCoord, Added<ChunkData>>,
        chunks: Query<'_, '_, &ChunkData>,
        map: Res<'_, ChunkMap>,
        blocks: Res<'_, Blocks>,
        planner: Res<'_, ChunkPlanner>,
    ) {
        // A sparse glass stack and an open-air stack have very different costs.
        // Check elapsed time between short scan slices so cheap columns can share a frame.
        const TIME_SLICE: Duration = Duration::from_millis(2);
        const CHECK_INTERVAL: usize = 16 * 1024;
        let deadline = Instant::now() + TIME_SLICE;
        columns
            .pending
            .recenter(planner.anchor.unwrap_or_default().0.xz());
        for coord in &added {
            columns.pending.insert(coord.0.0.x, coord.0.0.z);
        }
        while Instant::now() < deadline {
            let (key, mut bake) = if let Some(active) =
                columns.pending.active.take()
            {
                active
            } else if let Some((_, x, z)) = columns.pending.keys.pop_first() {
                (IVec2::new(x, z), SkyBake::default())
            } else {
                break;
            };
            if columns.ready.contains_key(&key) {
                continue;
            }
            let Some(scan) = Self::scan(key, &map, &chunks, &blocks.0) else {
                continue;
            };
            loop {
                let mut work = CHECK_INTERVAL;
                if let Some(heights) = bake.advance(&scan, &mut work) {
                    columns.publish(key, Arc::new(heights));
                    break;
                }
                if Instant::now() >= deadline {
                    columns.pending.active = Some((key, bake));
                    return;
                }
            }
        }
    }

    /// Evicts the column's index as its streamed layers leave the world.
    pub(crate) fn unload(&mut self, pos: ChunkPos) {
        let key = pos.0.xz();
        if self.ready.remove(&key).is_some() {
            for center in Self::neighbors(key) {
                self.meshable.remove(&center);
            }
        }
        if self.pending.active.as_ref().is_some_and(|(k, _)| *k == key) {
            self.pending.active = None;
        }
    }

    /// Enumerates the in-world horizontal columns within a mesh's sky sampling range.
    fn neighbors(key: IVec2) -> impl Iterator<Item = IVec2> {
        (-1..=1).flat_map(move |z| {
            (-1..=1).filter_map(move |x| {
                let p = key + IVec2::new(x, z);
                ChunkPos(IVec3::new(p.x, 0, p.y)).in_world().then_some(p)
            })
        })
    }

    /// Updates horizontal readiness once when a map arrives, shared by all vertical mesh candidates.
    fn publish(&mut self, key: IVec2, heights: Arc<SkyHeights>) {
        self.ready.insert(key, heights);
        self.meshable.extend(Self::neighbors(key).filter(|&center| {
            Self::neighbors(center)
                .all(|neighbor| self.ready.contains_key(&neighbor))
        }));
    }

    /// Returns the centers whose complete sky neighborhoods can be sent to mesh workers.
    pub(crate) fn meshable(&self) -> &HashSet<IVec2> {
        &self.meshable
    }

    /// Captures the current maps for a worker or an edit's conservative scatter bound.
    pub(crate) fn snapshot(&self, center: IVec2) -> SkyNeighborhood {
        SkyNeighborhood::from_columns(|offset| {
            self.ready.get(&(center + offset)).map(Arc::clone)
        })
    }

    /// Recomputes the edited ray and flags meshes whose samples could gain or lose daylight.
    pub(crate) fn edit(
        &mut self,
        cell: IVec3,
        map: &ChunkMap,
        chunks: &Query<'_, '_, &ChunkData>,
        registry: &BlockRegistry,
        dirty: &mut EntityHashSet,
    ) {
        let (pos, local) = ChunkPos::from_world(cell);
        let key = pos.0.xz();
        let xz = local.as_ivec3().xz();
        let Some(column) = self.ready.get_mut(&key) else {
            if let Some((active, bake)) = &mut self.pending.active
                && *active == key
                && let Some(scan) = Self::scan(key, map, chunks, registry)
            {
                bake.refresh(local, &scan);
            }
            return;
        };
        let old = column.height(local);
        let mut new = old;
        // An edit strictly below the highest closed boundary cannot change the direct ray.
        if cell.y >= old - 1
            && let Some(scan) = Self::scan(key, map, chunks, registry)
        {
            new = column.rescan(local, &scan);
        }
        // At a streaming edge, unpublished columns are open for this conservative bound.
        // No mesh can start there until its complete neighborhood is available.
        let sky = self.snapshot(key);
        let direct = old.min(new)..old.max(new);
        let reach = if direct.is_empty() {
            let Some(reach) = sky.scatter_reach(xz, cell.y) else {
                return;
            };
            reach
        } else {
            i32::from(BlockDef::MAX_LIGHT) - 1
        };
        let band = if direct.is_empty() {
            cell.y..=cell.y
        } else {
            cell.y.min(direct.start)..=cell.y.max(direct.end - 1)
        };
        let change = SkyChange {
            ray: xz,
            band,
            reach,
        };
        change.mark(&sky, old, key, map, dirty);
    }
}

/// A vertical interval of changed light paths, with a bounded Manhattan scatter radius.
struct SkyChange {
    ray: IVec2,
    band: std::ops::RangeInclusive<i32>,
    reach: i32,
}

impl SkyChange {
    /// Batches affected sample columns into 12-bit layer masks before touching the entity map.
    #[expect(
        clippy::indexing_slicing,
        reason = "a light radius fits the three surrounding chunk columns"
    )]
    fn mark(
        &self,
        sky: &SkyNeighborhood,
        old: i32,
        key: IVec2,
        map: &ChunkMap,
        dirty: &mut EntityHashSet,
    ) {
        let mut layers = [[0u16; 3]; 3];
        for dz in -self.reach..=self.reach {
            let span = self.reach - dz.abs();
            for dx in -span..=span {
                let sample = self.ray + IVec2::new(dx, dz);
                let remaining = span - dx.abs();
                let mut threshold = sky.height(sample);
                // Opening the shaft also changes cells that are now directly lit.
                if sample == self.ray {
                    threshold = threshold.max(old);
                }
                let low = self.band.start() - remaining;
                let high = (self.band.end() + remaining).min(threshold - 1);
                if low > high {
                    continue;
                }
                let first =
                    (low - 1).div_euclid(Chunk::SIZE).max(ChunkPos::MIN_Y);
                let last =
                    (high + 1).div_euclid(Chunk::SIZE).min(ChunkPos::MAX_Y - 1);
                if first > last {
                    continue;
                }
                let mask = ((1u16 << (last - first + 1)) - 1)
                    << (first - ChunkPos::MIN_Y);
                // A face can sample one cell outside the chunk on either side of a seam.
                let lo = (sample - IVec2::ONE)
                    .div_euclid(IVec2::splat(Chunk::SIZE))
                    + IVec2::ONE;
                let hi = (sample + IVec2::ONE)
                    .div_euclid(IVec2::splat(Chunk::SIZE))
                    + IVec2::ONE;
                for z in lo.y..=hi.y {
                    for x in lo.x..=hi.x {
                        layers[z.cast_unsigned() as usize]
                            [x.cast_unsigned() as usize] |= mask;
                    }
                }
            }
        }
        for (z, row) in layers.into_iter().enumerate() {
            for (x, mut mask) in row.into_iter().enumerate() {
                while mask != 0 {
                    let y = ChunkPos::MIN_Y + mask.trailing_zeros() as i32;
                    let pos = ChunkPos(IVec3::new(
                        key.x + x as i32 - 1,
                        y,
                        key.y + z as i32 - 1,
                    ));
                    if let Some(&entity) = map.0.get(&pos) {
                        dirty.insert(entity);
                    }
                    mask &= mask - 1;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A shared horizontal readiness decision follows publication, eviction and world edges.
    #[test]
    fn mesh_columns_unlock_only_with_all_in_world_neighbors() {
        let mut columns = SkyColumns::default();
        let air = Chunk::Uniform(voxel_block::BlockId::AIR);
        let registry = voxel_block::RegistryBuilder::builder()
            .states(&Default::default())
            .data(&Default::default())
            .models(&Default::default())
            .tags(&Default::default())
            .textures(&Default::default())
            .build()
            .build()
            .unwrap();
        let heights = Arc::new(SkyHeights::from(&SkyScan {
            layers: [&air; SkyScan::LAYERS],
            registry: &registry,
        }));
        let edge = i32::MAX.div_euclid(Chunk::SIZE);
        for center in [IVec2::ZERO, IVec2::splat(edge)] {
            let mut neighbors =
                SkyColumns::neighbors(center).collect::<Vec<_>>();
            assert_eq!(
                neighbors.len(),
                if center == IVec2::ZERO { 9 } else { 4 }
            );
            let last = neighbors.pop().unwrap();
            for key in neighbors {
                columns.publish(key, Arc::clone(&heights));
            }
            assert!(!columns.meshable.contains(&center));
            columns.publish(last, Arc::clone(&heights));
            assert!(columns.meshable.contains(&center));
            let snapshot = columns.snapshot(center);
            columns.unload(ChunkPos(IVec3::new(last.x, 0, last.y)));
            assert!(!columns.meshable.contains(&center));
            assert_eq!(snapshot.bounds(), [SkyHeights::BOTTOM; 2]);
            columns.publish(last, Arc::clone(&heights));
            assert!(columns.meshable.contains(&center));
        }
    }
}
