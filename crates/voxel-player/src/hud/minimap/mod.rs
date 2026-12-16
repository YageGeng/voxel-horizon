//! Session-local map of installed near terrain. Nothing here generates or requests columns.

mod surface;
mod view;

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    time::{Duration, Instant},
};

use bevy::{
    ecs::system::SystemParam,
    prelude::*,
    tasks::{AsyncComputeTaskPool, Task, futures::check_ready},
};
use surface::{Mask, Materials, Pixel, Pixels, SIDE};
use typed_builder::TypedBuilder;
use voxel_assets::Blocks;
use voxel_chunk::{CellEdit, ChunkPos};
use voxel_world::{ChunkData, ChunkMap};

use crate::LocalPlayer;
// Alternate map views consume only compressed samples, never the worker's voxel snapshots.
pub use surface::{Pixel as MapPixel, Surface as MapSurface};
pub use view::MinimapHud;

/// Resident cache and work counts for client diagnostics. No worker handles are retained.
#[derive(Clone, Copy, Debug, TypedBuilder)]
pub struct MapStats {
    /// Distinct columns with live or historical samples, including queued baselines.
    pub tiles: usize,
    /// Pending columns coalesced by key.
    pub queued: usize,
    /// Dispatched jobs that have not been collected yet.
    pub running: usize,
    /// Approximate cache bytes, budgeting a complete pixel array for every resident key.
    pub cache_bytes: usize,
}

/// Subscription numbers restart on reconnect. A replacement snapshot also invalidates old work.
#[derive(Clone, Copy, Eq, PartialEq)]
struct Ticket {
    session: u64,
    subscription: u64,
    dispatch: u64,
}

/// A tile holds only compressed top samples and bounded work metadata, never the voxel stack.
#[derive(TypedBuilder)]
struct Tile {
    #[builder(default)]
    ticket: Option<Ticket>,
    #[builder(default)]
    pixels: Option<Pixels>,
    #[builder(default)]
    current: bool,
    #[builder(default)]
    dirty: Mask,
    #[builder(default)]
    conflicts: Mask,
    // Rotate both across tiles and within a tile when more than two cells keep changing.
    #[builder(default)]
    last_rescan: u64,
    #[builder(default)]
    resume: usize,
    #[builder(default)]
    used: u64,
}

impl Tile {
    /// Publish only footprints the worker still owns. Drop any earlier generation's
    /// pixels before applying the first partial result of a reopened subscription.
    fn publish(&mut self, scanned: Mask, mut pixels: Pixels) -> bool {
        self.conflicts = scanned & self.dirty;
        let valid = scanned & !self.dirty;
        if valid == Mask::default() {
            return false;
        }
        if !self.current || valid == Mask::ALL {
            for index in self.conflicts.indices() {
                *pixels.get_mut(index).expect("conflict") = Pixel::default();
            }
            let changed =
                !self.current || self.pixels.as_ref() != Some(&pixels);
            self.pixels = Some(pixels);
            self.current = true;
            return changed;
        }
        let old = self.pixels.as_mut().expect("published tile has pixels");
        let mut changed = false;
        for index in valid.indices() {
            let next = *pixels.get(index).expect("projected pixel");
            let sample = old.get_mut(index).expect("cached pixel");
            changed |= *sample != next;
            *sample = next;
        }
        changed
    }
}

struct Job {
    ticket: Ticket,
    mask: Mask,
    task: Task<Pixels>,
}

/// The game notifies this optional resource only at committed mirror boundaries.
#[derive(Resource, TypedBuilder)]
#[builder(builder_method(vis = ""), builder_type(vis = ""))]
pub struct ExploredMap {
    #[builder(default, setter(skip))]
    tiles: HashMap<IVec2, Tile>,
    #[builder(default, setter(skip))]
    waiting: HashSet<IVec2>,
    // Remember whose turn it is when only one worker finishes between frames.
    #[builder(default, setter(skip))]
    prefer_new: bool,
    #[builder(default, setter(skip))]
    running: HashMap<IVec2, Job>,
    #[builder(default, setter(skip))]
    center: Option<IVec2>,
    #[builder(default, setter(skip))]
    window: Option<IVec2>,
    #[builder(default, setter(skip))]
    repaint: bool,
    #[builder(default)]
    session: u64,
    #[builder(default, setter(skip))]
    clock: u64,
    #[builder(default, setter(skip))]
    materials: Arc<Materials>,
}

impl Default for ExploredMap {
    /// Start without subscriptions, snapshots, or lazy content tables.
    fn default() -> Self {
        Self::builder().build()
    }
}

impl ExploredMap {
    /// Limit live, queued and historical keys together, even when traveling indefinitely.
    pub const CAPACITY: usize = 2048;
    const PARALLEL: usize = 4;
    const DISPATCH: usize = 2;
    // The 96-pixel viewport spans six whole tiles plus partial edges and one spare ring.
    const NEAR: i32 = 4;

    /// Estimate the session cache in constant time, excluding shared chunks and worker scratch.
    pub fn stats(&self) -> MapStats {
        // Account for the hash tables' control bytes and their spare buckets after churn.
        let buckets = |capacity: usize, entry: usize| {
            capacity.next_power_of_two() * (entry + 1)
        };
        let bytes = size_of::<Self>()
            + self.tiles.len() * size_of::<[Pixel; surface::AREA]>()
            + buckets(self.tiles.capacity(), size_of::<(IVec2, Tile)>())
            + buckets(self.waiting.capacity(), size_of::<IVec2>())
            + buckets(self.running.capacity(), size_of::<(IVec2, Job)>());
        MapStats::builder()
            .tiles(self.tiles.len())
            .queued(self.waiting.len())
            .running(self.running.len())
            .cache_bytes(bytes)
            .build()
    }

    /// Release workers, history and the prior session's coordinates even on a cancelled join.
    pub fn clear(&mut self) {
        let next = self.session.wrapping_add(1);
        *self = Self::builder().session(next).build();
    }

    /// Compare widened coordinates so opposite world edges can never appear adjacent.
    fn distance(&self, key: IVec2) -> i64 {
        (key.as_i64vec2() - self.center.unwrap_or_default().as_i64vec2())
            .abs()
            .max_element()
    }

    /// Keep the viewport ring, then live tiles, then recent history. Skip far overflow.
    fn make_room(&mut self, incoming: IVec2) -> bool {
        if self.tiles.len() < Self::CAPACITY {
            return true;
        }
        let Some((&key, tile)) = self.tiles.iter().min_by_key(|(key, tile)| {
            let distance = self.distance(**key);
            let active = tile.ticket.is_some();
            (
                distance <= i64::from(Self::NEAR),
                active,
                if active && !tile.current {
                    -distance
                } else {
                    0
                },
                tile.used,
            )
        }) else {
            return false;
        };
        if tile.ticket.is_some()
            && self.distance(incoming) > self.distance(key)
            && self.distance(incoming) > i64::from(Self::NEAR)
        {
            return false;
        }
        self.waiting.remove(&key);
        self.running.remove(&key);
        self.tiles.remove(&key);
        self.invalidate(key);
        true
    }

    /// Queue a complete baseline, an installed replacement layer or newly attached biomes.
    pub fn install(&mut self, key: IVec2, subscription: u64) {
        if !self.tiles.contains_key(&key) && !self.make_room(key) {
            return;
        }
        self.running.remove(&key);
        self.clock += 1;
        let tile = self
            .tiles
            .entry(key)
            .or_insert_with(|| Tile::builder().build());
        if tile.ticket.is_none_or(|t| t.subscription != subscription) {
            tile.current = false;
        }
        tile.ticket = Some(Ticket {
            session: self.session,
            subscription,
            dispatch: self.clock,
        });
        tile.dirty = Mask::ALL;
        tile.conflicts = Mask::default();
        tile.resume = 0;
        tile.last_rescan = 0;
        tile.used = self.clock;
        self.waiting.insert(key);
    }

    /// Mark only the edited footprints after the mirror accepted the complete revision.
    pub fn edit(
        &mut self,
        key: IVec2,
        subscription: u64,
        edits: &[(u16, CellEdit)],
    ) {
        let Some(tile) = self.tiles.get_mut(&key) else {
            return;
        };
        if edits.is_empty()
            || tile.ticket.is_none_or(|t| t.subscription != subscription)
        {
            return;
        }
        tile.dirty |= Mask::from(edits);
        if !self.running.contains_key(&key) {
            self.waiting.insert(key);
        }
    }

    /// Cancel immediately on the ordered unload, before the mirror retires its entities.
    pub fn retire(&mut self, key: IVec2) {
        self.running.remove(&key);
        self.waiting.remove(&key);
        let Some(tile) = self.tiles.get_mut(&key) else {
            return;
        };
        if tile.pixels.is_none() {
            self.tiles.remove(&key);
        } else {
            tile.ticket = None;
            tile.current = false;
            tile.dirty = Mask::default();
            tile.conflicts = Mask::default();
            self.invalidate(key);
        }
    }

    /// Keep history but discard any queued or finished work from a superseded subscription.
    fn retain_subscription(&mut self, key: IVec2, active: Option<u64>) -> bool {
        let Some(ticket) = self.tiles.get(&key).and_then(|tile| tile.ticket)
        else {
            return false;
        };
        if Some(ticket.subscription) == active {
            return true;
        }
        self.retire(key);
        false
    }

    /// Repaint only when the tile intersects the overscan or its north/west shading samples.
    fn invalidate(&mut self, key: IVec2) {
        if let Some(center) = self.window {
            let offset =
                key.as_i64vec2() * i64::from(SIDE) - center.as_i64vec2();
            if offset.max_element() < i64::from(view::HALF)
                && offset.min_element() >= i64::from(-view::HALF - SIDE)
            {
                self.repaint = true;
            }
        }
    }

    /// Fetch a horizontal span with one cache lookup per tile, including unknown areas.
    /// `first` is in world-aligned 2×2 pixels. A known pixel is paired with its live
    /// subscription status so callers can distinguish current terrain from history.
    pub fn row(
        &self,
        first: IVec2,
        width: usize,
    ) -> impl Iterator<Item = Option<(Pixel, bool)>> {
        let key = first.div_euclid(IVec2::splat(SIDE));
        let local = first.rem_euclid(IVec2::splat(SIDE)).as_uvec2();
        let start = local.y as usize * SIDE as usize;
        let skip = local.x as usize;
        let count = (width + skip).div_ceil(SIDE as usize);
        (0..count)
            .flat_map(move |column| {
                let tile = self.tiles.get(&(key + IVec2::X * column as i32));
                let live = tile.is_some_and(|t| t.current);
                let row =
                    tile.and_then(|t| t.pixels.as_ref()).and_then(|pixels| {
                        pixels.get(start..start + SIDE as usize)
                    });
                (0..SIDE as usize).map(move |i| {
                    let pixel = *row?.get(i)?;
                    (pixel.surface != surface::Surface::Unknown)
                        .then_some((pixel, live))
                })
            })
            .skip(skip)
            .take(width)
    }
}

/// The read-only terrain context behind a projection. No seed or generation API is available.
#[derive(SystemParam)]
struct Terrain<'w, 's> {
    chunks: Res<'w, ChunkMap>,
    data: Query<'w, 's, &'static ChunkData>,
    blocks: Res<'w, Blocks>,
}

impl Terrain<'_, '_> {
    /// Require every layer and the biome tile from the same complete mirror before sharing arcs.
    fn capture(
        &self,
        key: IVec2,
        materials: &Arc<Materials>,
    ) -> Option<surface::Stack> {
        let index = &self.chunks.0;
        if !index.ready(key) {
            return None;
        }
        let biomes = Arc::clone(index.biomes(key)?);
        // Validate the entire stack, but skip uniform sky once per capture rather
        // than cloning its arcs and scanning it again for every surface sample.
        let mut layers = Vec::new();
        for y in (ChunkPos::MIN_Y..ChunkPos::MAX_Y).rev() {
            let entity = index.get(&ChunkPos(IVec3::new(key.x, y, key.y)))?;
            let chunk = &self.data.get(*entity).ok()?.0;
            if layers.is_empty() {
                if chunk
                    .uniform()
                    .is_some_and(|id| materials.get(id).is_none())
                {
                    continue;
                }
                layers.reserve_exact(
                    (y - ChunkPos::MIN_Y + 1).cast_unsigned() as usize
                );
            }
            layers.push(Arc::clone(chunk));
        }
        // The retained prefix stays indexed from MIN_Y, including gaps below overhangs.
        layers.reverse();
        Some(surface::Stack {
            layers,
            biomes,
            materials: Arc::clone(materials),
        })
    }
}

/// Called once after network installation and replay, including for shared integrated columns.
#[derive(SystemParam)]
pub struct MapProjection<'w, 's> {
    map: ResMut<'w, ExploredMap>,
    terrain: Terrain<'w, 's>,
    player: Single<'w, 's, &'static Transform, With<LocalPlayer>>,
}

impl MapProjection<'_, '_> {
    /// Discover evicted resident tiles on center changes, then collect and dispatch bounded work.
    pub fn advance(&mut self, subscription: impl Fn(IVec2) -> Option<u64>) {
        let center =
            ChunkPos::from_world(self.player.translation.floor().as_ivec3())
                .0
                .0
                .xz();
        if self.map.center != Some(center) {
            self.recenter(center, &subscription);
        }
        if self.map.running.is_empty() && self.map.waiting.is_empty() {
            return;
        }
        if self.map.materials.is_empty() {
            self.map.materials =
                Arc::new(Materials::from(self.terrain.blocks.0.as_ref()));
        }
        // The mirror can change lifetime without the player crossing a tile boundary.
        self.collect(&subscription);
        for _ in 0..ExploredMap::DISPATCH {
            if self.map.running.len() == ExploredMap::PARALLEL
                || self.map.waiting.is_empty()
            {
                break;
            }
            self.dispatch(&subscription);
        }
    }

    /// A teleport cancels the previous view's snapshots. Revisit only locally resident columns.
    fn recenter(
        &mut self,
        center: IVec2,
        subscription: &impl Fn(IVec2) -> Option<u64>,
    ) {
        let map = &mut *self.map;
        if map.center.is_some()
            && map.distance(center) > i64::from(ExploredMap::NEAR * 2)
        {
            for (key, job) in map.running.drain() {
                if let Some(tile) = map.tiles.get_mut(&key) {
                    tile.dirty |= job.mask;
                    map.waiting.insert(key);
                }
            }
        }
        map.center = Some(center);
        map.clock += 1;
        let radius = ExploredMap::NEAR;
        for z in -radius..=radius {
            for x in -radius..=radius {
                let key = center + IVec2::new(x, z);
                if let Some(tile) = map.tiles.get_mut(&key) {
                    tile.used = map.clock;
                }
                let active = subscription(key);
                if !map.retain_subscription(key, active)
                    && let Some(sequence) = active
                    && self.terrain.chunks.0.ready(key)
                    && self.terrain.chunks.0.biomes(key).is_some()
                {
                    map.install(key, sequence);
                }
            }
        }
    }

    /// Alternate visible edits and newly explored surfaces across actual launches.
    fn dispatch(&mut self, subscription: &impl Fn(IVec2) -> Option<u64>) {
        let map = &mut *self.map;
        let Some(&key) = map.waiting.iter().min_by_key(|&&key| {
            let distance = map.distance(key);
            let tile = map.tiles.get(&key).expect("queued tile");
            // Stream new baselines near-first. Give equally visible edits to the
            // least recently dispatched tile so busy water cannot starve its neighbors.
            let last = tile
                .ticket
                .filter(|_| tile.current)
                .map_or(0, |t| t.dispatch);
            (
                distance > i64::from(ExploredMap::NEAR),
                tile.current == map.prefer_new,
                last,
                distance,
                key.to_array(),
            )
        }) else {
            return;
        };
        map.waiting.remove(&key);
        if !map.retain_subscription(key, subscription(key)) {
            return;
        }
        let Some(stack) = self.terrain.capture(key, &map.materials) else {
            // A disappearing layer cannot leave an apparently current tile with no job.
            map.retire(key);
            return;
        };
        let Some(tile) = map.tiles.get_mut(&key) else {
            return;
        };
        let Some(ticket) = &mut tile.ticket else {
            return;
        };
        map.clock += 1;
        ticket.dispatch = map.clock;
        // A failed capture cannot consume the other class's next opportunity.
        map.prefer_new = tile.current;
        let mask = std::mem::take(&mut tile.dirty);
        let task = AsyncComputeTaskPool::get()
            .spawn(async move { stack.project(mask) });
        map.running.insert(
            key,
            Job {
                ticket: *ticket,
                mask,
                task,
            },
        );
    }

    /// Publish non-conflicting pixels and bound rescans of repeatedly invalidated water cells.
    fn collect(&mut self, subscription: &impl Fn(IVec2) -> Option<u64>) {
        let map = &mut *self.map;
        let mut rescue = 2;
        let mut started = None;
        // Never wait on workers. Bounded scratch avoids a per-frame result allocation.
        let mut results = [const { None }; ExploredMap::PARALLEL];
        for (slot, (&key, job)) in results.iter_mut().zip(&mut map.running) {
            *slot = check_ready(&mut job.task).map(|pixels| (key, pixels));
        }
        // Hash iteration order must not decide which of four ready jobs gets the small budget.
        results.sort_unstable_by_key(|result| {
            result
                .as_ref()
                .and_then(|(key, _)| map.tiles.get(key))
                .map(|tile| tile.last_rescan)
        });
        for (key, mut pixels) in results.into_iter().flatten() {
            let Some(job) = map.running.remove(&key) else {
                continue;
            };
            // A matching dispatch ID alone does not prove that the authority is still live.
            if !map.retain_subscription(key, subscription(key)) {
                continue;
            }
            let Some(tile) = map.tiles.get_mut(&key) else {
                continue;
            };
            if tile.ticket != Some(job.ticket) {
                continue;
            }
            let conflicts = job.mask & tile.dirty;
            let repeated = conflicts & tile.conflicts;
            if rescue > 0 && repeated != Mask::default() {
                let timer = started.get_or_insert_with(Instant::now);
                let limit = Duration::from_micros(100);
                if timer.elapsed() < limit
                    && let Some(stack) =
                        self.terrain.capture(key, &map.materials)
                {
                    let start = tile.resume;
                    let indices = repeated
                        .indices()
                        .skip_while(|&i| i < start)
                        .chain(repeated.indices().take_while(|&i| i < start));
                    for index in indices {
                        if rescue == 0 || timer.elapsed() >= limit {
                            break;
                        }
                        *pixels.get_mut(index).expect("marked pixel") =
                            stack.pixel(index);
                        tile.dirty.clear(index);
                        tile.resume = (index + 1) % surface::AREA;
                        tile.last_rescan = map.clock;
                        rescue -= 1;
                    }
                }
            }
            let changed = tile.publish(job.mask, pixels);
            if tile.dirty != Mask::default() {
                map.waiting.insert(key);
            }
            if changed {
                map.invalidate(key);
            }
        }
    }
}
