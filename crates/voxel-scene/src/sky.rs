//! World-owned daylight thresholds, synchronized with chunk arrivals and block edits.

use std::{
    collections::{BTreeSet, HashMap, HashSet},
    sync::{Arc, Weak},
};

use bevy::{
    ecs::{entity::EntityHashSet, system::SystemParam},
    prelude::*,
    tasks::{AsyncComputeTaskPool, Task, futures::check_ready},
};
use voxel_assets::Blocks;
use voxel_block::{BlockDef, BlockRegistry};
use voxel_chunk::{Chunk, ChunkPos, SkyHeights, SkyNeighborhood, SkyScan};

use crate::eye::RenderAnchor;
use voxel_world::{
    BlockShapesChanged, ChunkCoord, ChunkData, ChunkMap, NeedsMesh,
};

/// Complete nearby columns first when many cached stacks arrive together.
#[derive(Default)]
struct PendingColumns {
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
    /// Stacks baking on workers, from the chunks they held when the bake started.
    running: HashMap<IVec2, Task<SkyHeights>>,
    /// Running bakes an edit or a new layer outdated; their results are baked again.
    stale: HashSet<IVec2>,
}

/// Every layer of one column, owned so a worker can bake it.
struct SkyStack([Arc<Chunk>; SkyScan::LAYERS]);

impl SkyStack {
    /// Bakes the column's full map with `registry`'s block optics.
    fn bake(&self, registry: &BlockRegistry) -> SkyHeights {
        let scan = SkyScan {
            layers: self.0.each_ref().map(Arc::as_ref),
            registry,
        };
        SkyHeights::from(&scan)
    }
}

/// Borrow the nine stacks covering the rain volume once per mesh update.
pub(crate) struct RainWindow<'a> {
    center: IVec2,
    maps: [Option<&'a Arc<SkyHeights>>; 9],
    source: &'a SkyColumns,
}

/// Weak references keep allocation identities unique without retaining
/// unloaded roofs. SkyHeights::rescan uses Arc::make_mut, which detaches
/// even a sole owner's weak references when an edit changes the map.
#[derive(Default)]
pub(crate) struct RainRoofs([Option<Weak<SkyHeights>>; 9]);

impl RainRoofs {
    /// Track only the nine published maps used by this camera. Reuse the
    /// existing weak handles while a moving storm samples the same roofs.
    pub(crate) fn refresh(&mut self, window: &RainWindow<'_>) -> bool {
        let mut changed = false;
        for (old, current) in self.0.iter_mut().zip(window.maps) {
            if old.as_ref().map(Weak::as_ptr) != current.map(Arc::as_ptr) {
                *old = current.map(Arc::downgrade);
                changed = true;
            }
        }
        changed
    }
}

impl RainWindow<'_> {
    /// Extreme slanted tails can leave the local window.
    pub(crate) fn rain_height(&self, point: IVec2) -> Option<i32> {
        let (pos, local) =
            ChunkPos::from_world(IVec3::new(point.x, 0, point.y));
        let offset = pos.0.xz() - self.center;
        if offset.abs().max_element() > 1 {
            return self.source.rain_height(point);
        }
        let index = (offset.y * 3 + offset.x + 4).cast_unsigned() as usize;
        self.maps.get(index)?.map(|map| map.rain_height(local))
    }
}

/// Loaded terrain shared by sky scans and edit invalidation.
#[derive(SystemParam)]
pub(crate) struct SkyTerrain<'w, 's> {
    map: Res<'w, ChunkMap>,
    chunks: Query<'w, 's, &'static ChunkData>,
    blocks: Res<'w, Blocks>,
}

impl SkyTerrain<'_, '_> {
    /// Shares every layer of the column once all are loaded, bottom up, for a worker.
    fn stack(&self, key: IVec2) -> Option<SkyStack> {
        let mut layers = Vec::with_capacity(SkyScan::LAYERS);
        for y in ChunkPos::MIN_Y..ChunkPos::MAX_Y {
            let pos = ChunkPos(IVec3::new(key.x, y, key.y));
            let data = self.chunks.get(*self.map.0.get(&pos)?).ok()?;
            layers.push(Arc::clone(&data.0));
        }
        layers.try_into().ok().map(SkyStack)
    }

    /// Builds a scanner only after every vertical layer is loaded, in bottom-up order.
    fn scan(&self, key: IVec2) -> Option<SkyScan<'_>> {
        let layer_at = |y| {
            let pos = ChunkPos(IVec3::new(key.x, y, key.y));
            Some(self.chunks.get(*self.map.0.get(&pos)?).ok()?.0.as_ref())
        };
        let mut layers = [layer_at(ChunkPos::MIN_Y)?; SkyScan::LAYERS];
        for (layer, y) in layers
            .iter_mut()
            .skip(1)
            .zip(ChunkPos::MIN_Y + 1..ChunkPos::MAX_Y)
        {
            *layer = layer_at(y)?;
        }
        Some(SkyScan {
            layers,
            registry: &self.blocks.0,
        })
    }
}

impl SkyColumns {
    /// Resolve hash keys outside the per-particle inner loop.
    pub(crate) fn rain_window(&self, eye: Vec3) -> RainWindow<'_> {
        let center = ChunkPos::from_world(eye.floor().as_ivec3()).0.0.xz();
        let maps = std::array::from_fn(|i| {
            let key =
                center + IVec2::new((i % 3) as i32 - 1, (i / 3) as i32 - 1);
            self.ready.get(&key)
        });
        RainWindow {
            center,
            maps,
            source: self,
        }
    }

    /// Unknown columns are not open sky. This keeps rain out of unloading
    /// buildings and hidden until the authoritative column has been scanned.
    pub(crate) fn rain_height(&self, point: IVec2) -> Option<i32> {
        let (pos, local) =
            ChunkPos::from_world(IVec3::new(point.x, 0, point.y));
        self.ready
            .get(&pos.0.xz())
            .map(|map| map.rain_height(local))
    }

    /// Publishes a stack after generation or restoration, independent of layer arrival order.
    /// Whole stacks bake on workers, nearest first, so the scans never hold up a frame.
    pub(crate) fn initialize(
        mut columns: ResMut<'_, Self>,
        added: Query<'_, '_, &ChunkCoord, Added<ChunkData>>,
        terrain: SkyTerrain<'_, '_>,
        anchor: RenderAnchor<'_, '_>,
    ) {
        // Enough bakes to keep up with fast flight without crowding out the mesh workers.
        const IN_FLIGHT: usize = 8;
        // Scheduling a scan does not change any published roof. Only publishing
        // the result, an eviction or a world edit invalidates cached rain.
        let this = columns.bypass_change_detection();
        this.pending
            .recenter(anchor.chunk().unwrap_or_default().0.xz());
        for coord in &added {
            let key = coord.0.0.xz();
            // A bake that started before this layer arrived must not publish.
            if this.running.contains_key(&key) {
                this.stale.insert(key);
            }
            this.pending.insert(key.x, key.y);
        }
        let mut finished = Vec::new();
        this.running.retain(|&key, task| match check_ready(task) {
            Some(heights) => {
                finished.push((key, heights));
                false
            },
            None => true,
        });
        for (key, heights) in finished {
            let this = columns.bypass_change_detection();
            if this.stale.remove(&key) {
                this.pending.insert(key.x, key.y);
            } else {
                columns.publish(key, Arc::new(heights));
            }
        }
        let this = columns.bypass_change_detection();
        while this.running.len() < IN_FLIGHT
            && let Some((_, x, z)) = this.pending.keys.pop_first()
        {
            let key = IVec2::new(x, z);
            if this.ready.contains_key(&key) || this.running.contains_key(&key)
            {
                continue;
            }
            // An incomplete stack is queued again when its missing layer arrives.
            let Some(stack) = terrain.stack(key) else {
                continue;
            };
            let registry = Arc::clone(&terrain.blocks.0);
            let task = AsyncComputeTaskPool::get()
                .spawn(async move { stack.bake(&registry) });
            this.running.insert(key, task);
        }
    }

    /// Evicts the column's index as its streamed layers leave the world.
    pub(crate) fn unload(
        event: On<'_, '_, Remove<ChunkCoord>>,
        coords: Query<'_, '_, &ChunkCoord>,
        mut columns: ResMut<'_, Self>,
    ) {
        if let Ok(coord) = coords.get(event.entity) {
            columns.evict(coord.0.0.xz());
        }
    }

    /// Discards sky data and queued scans from the world being left.
    pub(crate) fn clear(mut columns: ResMut<'_, Self>) {
        *columns = Self::default();
    }

    /// Drops one column and refreshes the readiness of every mesh that sampled it.
    fn evict(&mut self, key: IVec2) {
        if self.ready.remove(&key).is_some() {
            for center in Self::neighbors(key) {
                self.meshable.remove(&center);
            }
        }
        // Dropping the task cancels a bake nobody will read.
        self.running.remove(&key);
        self.stale.remove(&key);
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

    /// Refreshes client light paths after a terrain edit commits.
    pub(crate) fn update_edits(
        event: On<'_, '_, BlockShapesChanged>,
        mut columns: ResMut<'_, Self>,
        terrain: SkyTerrain<'_, '_>,
        mut commands: Commands<'_, '_>,
    ) {
        let mut dirty = EntityHashSet::default();
        let blocks = &terrain.blocks.0;
        for &(cell, before, after) in &event.0 {
            // Replicated primary edits include material changes with identical optics.
            let light_changed =
                !blocks.state(before).same_light_shape(blocks.state(after));
            if light_changed
                || blocks.catches_rain(before) != blocks.catches_rain(after)
            {
                columns.edit(cell, light_changed, &terrain, &mut dirty);
            }
        }
        for entity in dirty {
            commands.entity(entity).insert(NeedsMesh);
        }
    }

    /// Recomputes the edited ray and flags meshes whose samples could gain or lose daylight.
    fn edit(
        &mut self,
        cell: IVec3,
        light_changed: bool,
        terrain: &SkyTerrain<'_, '_>,
        dirty: &mut EntityHashSet,
    ) {
        let (pos, local) = ChunkPos::from_world(cell);
        let key = pos.0.xz();
        let xz = local.as_ivec3().xz();
        let Some(column) = self.ready.get_mut(&key) else {
            // A running bake read the chunks before this edit; bake the column again.
            if self.running.contains_key(&key) {
                self.stale.insert(key);
            }
            return;
        };
        let old = column.height(local);
        let mut new = old;
        // A transparent change under an existing roof cannot affect either ray.
        if !light_changed && cell.y < column.rain_height(local) - 1 {
            return;
        }
        // An edit strictly below the highest closed boundary cannot change the direct ray.
        if cell.y >= old - 1
            && let Some(scan) = terrain.scan(key)
        {
            new = column.rescan(local, &scan);
        }
        // A rescan sees every edit in the batch. Preserve a simultaneous change
        // to the direct ray even if this particular cell only intercepts rain.
        if !light_changed && old == new {
            return;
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
        change.mark(&sky, old, key, &terrain.map, dirty);
    }
}

/// A vertical interval of changed light paths, with a bounded Manhattan scatter radius.
struct SkyChange {
    ray: IVec2,
    band: std::ops::RangeInclusive<i32>,
    reach: i32,
}

impl SkyChange {
    /// Batches affected sample columns into 128-bit masks covering Veloren mountains before touching the entity map.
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
        let mut layers = [[0u128; 3]; 3];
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
                let mask = ((1u128 << (last - first + 1)) - 1)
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
    use voxel_chunk::SkyBake;

    /// A transparent roof stops precipitation but leaves direct light unchanged.
    /// A partial bake and a completed map must both reflect its removal immediately.
    #[test]
    fn rain_hits_glass_water_and_canopies_instead_of_the_floor() {
        use voxel_chunk::LocalPos;
        let rules = voxel_assets::ContentRules::load_dir(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../assets/content"),
        )
        .unwrap();
        let registry = rules.blocks.0.as_ref();
        let air = Chunk::Uniform(voxel_block::BlockId::AIR);
        let mut layers = [&air; SkyScan::LAYERS];
        let ground = Chunk::Uniform(
            registry.default_state(registry.block_by_name("stone").unwrap()),
        );
        let base = (-ChunkPos::MIN_Y) as usize;
        layers[base] = &ground;
        let dry = SkyScan { layers, registry };
        let site = LocalPos::from_index(0).unwrap();
        for kind in ["glass", "water", "birch_leaves"] {
            let roof = Chunk::Uniform(
                registry.default_state(registry.block_by_name(kind).unwrap()),
            );
            let mut layers = dry.layers;
            layers[base + 2] = &roof;
            let wet = SkyScan { layers, registry };
            let mut map = Arc::new(SkyHeights::from(&wet));
            assert_eq!(map.rain_height(site), 3 * Chunk::SIZE, "{kind}");
            if kind == "glass" {
                assert_eq!(map.height(site), Chunk::SIZE);
            }
            let before = Arc::clone(&map);
            map.rescan(site, &dry);
            assert_eq!(map.rain_height(site), Chunk::SIZE);
            assert_eq!(before.rain_height(site), 3 * Chunk::SIZE);
            // A paused view may be the only observer of a published map.
            // A no-op rescan must keep that stamp, even with a glass roof
            // whose removal changes rain height but not direct light.
            let mut columns = SkyColumns::default();
            columns.publish(IVec2::ZERO, before);
            let mut roofs = RainRoofs::default();
            assert!(roofs.refresh(&columns.rain_window(Vec3::ZERO)));
            for (scan, changed) in [(&wet, false), (&dry, true)] {
                let column = columns.ready.get_mut(&IVec2::ZERO).unwrap();
                assert_eq!(Arc::strong_count(column), 1);
                column.rescan(site, scan);
                assert_eq!(
                    roofs.refresh(&columns.rain_window(Vec3::ZERO)),
                    changed,
                    "{kind}"
                );
            }
            let mut bake = SkyBake::default();
            let mut budget = 1;
            assert!(bake.advance(&wet, &mut budget).is_none());
            bake.refresh(site, &dry);
            let mut budget = usize::MAX;
            let mapped = bake.advance(&dry, &mut budget).unwrap();
            assert_eq!(mapped.rain_height(site), Chunk::SIZE);
        }
    }

    /// A stack of air should let all rain and skylight pass.
    fn open_sky() -> Arc<SkyHeights> {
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
        Arc::new(SkyHeights::from(&SkyScan {
            layers: [&air; SkyScan::LAYERS],
            registry: &registry,
        }))
    }

    /// Local and remote primary writes both update rain without blocking the light path.
    #[test]
    fn glass_roof_updates_rain_without_blocking_sky() {
        use bevy::ecs::system::RunSystemOnce;
        use voxel_block::BlockId;
        use voxel_chunk::CellEdit;
        use voxel_world::{ChunkRevision, RemoteChunks, VoxelWorld};

        let rules = voxel_assets::ContentRules::load_dir(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../assets/content"),
        )
        .unwrap();
        let glass = rules.blocks.0.state_by_name("glass").unwrap();
        let mut world = World::new();
        world.insert_resource(rules.blocks);
        world.init_resource::<ChunkMap>();
        world.init_resource::<SkyColumns>();
        world.add_observer(SkyColumns::update_edits);
        let air = Arc::new(Chunk::Uniform(BlockId::AIR));
        for y in ChunkPos::MIN_Y..ChunkPos::MAX_Y {
            RemoteChunks(&mut world).install_snapshot(
                ChunkPos(IVec3::Y * y),
                ChunkRevision(0),
                Arc::clone(&air),
            );
        }
        let open = open_sky();
        let site = voxel_chunk::LocalPos::from_index(0).unwrap();
        let ground = open.rain_height(site);
        world
            .resource_mut::<SkyColumns>()
            .publish(IVec2::ZERO, open);
        let pos = ChunkPos(IVec3::Y);
        assert!(RemoteChunks(&mut world).apply_delta(
            pos,
            ChunkRevision(0),
            ChunkRevision(1),
            &[(0, CellEdit::Set(glass))],
        ));
        let sky = &world.resource::<SkyColumns>().ready[&IVec2::ZERO];
        assert_eq!(sky.height(site), ground);
        assert_eq!(sky.rain_height(site), Chunk::SIZE + 1);
        RemoteChunks(&mut world).install_snapshot(pos, ChunkRevision(2), air);
        assert_eq!(
            world.resource::<SkyColumns>().rain_height(IVec2::ZERO),
            Some(ground)
        );
        // The local editor filters shape notifications before they reach the scene.
        for (id, rain) in [(glass, Chunk::SIZE + 1), (BlockId::AIR, ground)] {
            world
                .run_system_once(move |mut editor: VoxelWorld<'_, '_>| {
                    editor.set_block(pos.origin(), id)
                })
                .unwrap()
                .unwrap();
            let sky = &world.resource::<SkyColumns>().ready[&IVec2::ZERO];
            assert_eq!(sky.height(site), ground);
            assert_eq!(sky.rain_height(site), rain);
        }
    }

    /// A bake that read the chunks before they changed must not publish: the column is baked
    /// again from the current chunks, and eviction cancels a bake nobody will read.
    #[test]
    fn outdated_bakes_bake_again() {
        AsyncComputeTaskPool::get_or_init(bevy::tasks::TaskPool::default);
        let rules = voxel_assets::ContentRules::load_dir(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../assets/content"),
        )
        .unwrap();
        let stone = rules
            .blocks
            .0
            .default_state(rules.blocks.0.block_by_name("stone").unwrap());
        let mut world = World::new();
        world.insert_resource(rules.blocks.clone());
        world.init_resource::<SkyColumns>();
        let mut map = ChunkMap::default();
        let mut top = Entity::PLACEHOLDER;
        for y in ChunkPos::MIN_Y..ChunkPos::MAX_Y {
            let pos = ChunkPos(IVec3::new(0, y, 0));
            let air = Arc::new(Chunk::Uniform(voxel_block::BlockId::AIR));
            top = world.spawn((ChunkCoord(pos), ChunkData(air))).id();
            map.0.insert(pos, top);
        }
        world.insert_resource(map);
        // One registered system, so layers count as added only on its first run.
        let initialize = world.register_system(SkyColumns::initialize);
        let bake = |world: &mut World| world.run_system(initialize).unwrap();
        bake(&mut world);
        assert!(
            world
                .resource::<SkyColumns>()
                .running
                .contains_key(&IVec2::ZERO)
        );
        // An edit replaces the top layer while the open-air bake runs.
        world
            .entity_mut(top)
            .insert(ChunkData(Arc::new(Chunk::Uniform(stone))));
        world.resource_mut::<SkyColumns>().stale.insert(IVec2::ZERO);
        let site = voxel_chunk::LocalPos::from_index(0).unwrap();
        let deadline =
            std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !world
            .resource::<SkyColumns>()
            .ready
            .contains_key(&IVec2::ZERO)
        {
            assert!(
                std::time::Instant::now() < deadline,
                "bake never published"
            );
            bake(&mut world);
        }
        let roof =
            world.resource::<SkyColumns>().ready[&IVec2::ZERO].height(site);
        assert_eq!(
            roof,
            ChunkPos::MAX_Y * Chunk::SIZE,
            "published the outdated bake"
        );
        // Eviction drops a queued or running bake.
        let mut columns = world.resource_mut::<SkyColumns>();
        columns.running.insert(
            IVec2::ONE,
            AsyncComputeTaskPool::get().spawn(std::future::pending()),
        );
        columns.stale.insert(IVec2::ONE);
        columns.evict(IVec2::ONE);
        assert!(columns.running.is_empty() && columns.stale.is_empty());
    }

    /// Rain crosses signed column seams. Long tails can also leave the
    /// nine cached stacks, where they must use the full sky lookup.
    #[test]
    fn rain_window_matches_sparse_roofs_across_signed_seams() {
        let mut columns = SkyColumns::default();
        let heights = open_sky();
        for x in -3..=3 {
            for z in -3..=3 {
                if (x + z * 2) % 3 != 0 {
                    columns.publish(IVec2::new(x, z), Arc::clone(&heights));
                }
            }
        }
        for center in [-32.1, -0.1, 0., 31.9] {
            let window = columns.rain_window(Vec3::new(center, 3., -center));
            for x in [-65, -33, -32, -1, 0, 31, 32, 63, 64] {
                for z in [-65, -33, -32, -1, 0, 31, 32, 63, 64] {
                    let p = IVec2::new(x, z);
                    assert_eq!(window.rain_height(p), columns.rain_height(p));
                }
            }
        }
    }

    /// Create a fixed wet view without starting the renderer or a window.
    fn rain_scene() -> (App, Entity) {
        use voxel_core::{DayTime, GameState, WeatherKind};
        use voxel_render::{
            CameraEnvironment, CloudQuality, ShaderOptions, SkyFrame,
            WeatherFrame,
        };
        let mut app = App::new();
        // Mirror the visibility requirement normally installed by Bevy.
        app.register_required_components::<Mesh3d, Visibility>();
        let mut columns = SkyColumns::default();
        let heights = open_sky();
        for key in SkyColumns::neighbors(IVec2::ZERO) {
            columns.publish(key, Arc::clone(&heights));
        }
        let frame = WeatherFrame::builder()
            .air(WeatherKind::Rain.into())
            .drift(Vec2::ZERO)
            .snowy(false)
            .exposed(true)
            .flash(0.)
            .build();
        let mut options = ShaderOptions::default();
        options.atmosphere.clouds = CloudQuality::Ultra;
        let day = DayTime {
            ticks: DayTime::START,
            advance: false,
        };
        app.insert_resource(State::new(GameState::InGame))
            .insert_resource(day)
            .insert_resource(SkyFrame::from(day))
            .insert_resource(columns)
            .insert_resource(frame)
            .insert_resource(options)
            .init_resource::<Time<Virtual>>()
            .init_resource::<Assets<Mesh>>()
            .init_resource::<Assets<StandardMaterial>>()
            .add_plugins(crate::weather::WeatherPlugin);
        let camera = app
            .world_mut()
            .spawn((Camera::default(), CameraEnvironment::default()))
            .id();
        (app, camera)
    }

    /// Empty batches and unrelated columns must not wake the mesh extractor.
    #[test]
    fn rain_only_publishes_nonempty_local_changes() {
        use voxel_core::DayTime;
        let (mut app, _) = rain_scene();
        app.add_plugins((
            bevy::app::TaskPoolPlugin::default(),
            AssetPlugin::default(),
        ))
        .init_asset::<Mesh>();
        app.update();
        app.update();
        let mut cursor = app
            .world()
            .resource::<Messages<AssetEvent<Mesh>>>()
            .get_cursor_current();
        let mut changes = |app: &mut App| {
            app.update();
            cursor
                .read(app.world().resource::<Messages<AssetEvent<Mesh>>>())
                .filter(|event| matches!(event, AssetEvent::Modified { .. }))
                .count()
        };
        app.world_mut().resource_mut::<DayTime>().advance = true;
        app.world_mut()
            .resource_mut::<Time<Virtual>>()
            .advance_by(DayTime::TICK);
        assert_eq!(changes(&mut app), 1, "moving rain in this frame");
        let roofs = app.world_mut().remove_resource::<SkyColumns>().unwrap();
        app.init_resource::<SkyColumns>();
        for _ in 0..3 {
            app.world_mut()
                .resource_mut::<Time<Virtual>>()
                .advance_by(DayTime::TICK);
            assert_eq!(changes(&mut app), 0, "hidden mesh");
        }
        app.world_mut().resource_mut::<DayTime>().advance = false;
        app.insert_resource(roofs);
        assert_eq!(changes(&mut app), 1, "visible again");
        assert_eq!(changes(&mut app), 0, "paused");
    }

    /// Paused rain still follows lightning outside the local roof window.
    #[test]
    fn distant_roofs_only_affect_rain_at_the_active_bolt() {
        use voxel_render::WeatherFrame;
        let (mut app, _) = rain_scene();
        app.update();
        let count = |app: &App| {
            let assets = app.world().resource_ref::<Assets<Mesh>>();
            (
                assets.last_changed(),
                assets.iter().next().unwrap().1.count_vertices(),
            )
        };
        let before = count(&app);
        let remote = IVec2::new(10, 1);
        app.world_mut()
            .resource_mut::<SkyColumns>()
            .publish(remote, open_sky());
        app.update();
        assert_eq!(count(&app), before);
        app.world_mut().resource_mut::<WeatherFrame>().drift += Vec2::X;
        app.update();
        assert_eq!(count(&app), before);
        let mut weather = app.world_mut().resource_mut::<WeatherFrame>();
        weather.flash = 0.8;
        weather.bolt = Some(voxel_core::Lightning {
            tick: 21,
            point: (remote * Chunk::SIZE).to_array(),
        });
        app.update();
        assert!(count(&app).1 > before.1);
        app.world_mut().resource_mut::<SkyColumns>().evict(remote);
        app.update();
        assert_eq!(count(&app).1, before.1);
    }

    /// Paused rain keeps its mesh until the view, settings or roofs change.
    #[test]
    fn paused_rain_reuses_geometry_and_tracks_shelter() {
        use voxel_render::{CameraEnvironment, CloudQuality, ShaderOptions};
        let (mut app, camera) = rain_scene();
        app.update();
        let geometry = |app: &App| {
            let assets = app.world().resource_ref::<Assets<Mesh>>();
            let (id, mesh) = assets.iter().next().unwrap();
            let positions = mesh
                .attribute(Mesh::ATTRIBUTE_POSITION)
                .unwrap()
                .as_float3()
                .unwrap();
            assert_eq!(mesh.indices().unwrap().len(), positions.len() / 4 * 6);
            (
                assets.last_changed(),
                id,
                positions.len(),
                positions.as_ptr(),
            )
        };
        let first = geometry(&app);
        assert!(first.2 > 0);
        app.update();
        assert_eq!(geometry(&app), first);
        app.world_mut()
            .resource_mut::<ShaderOptions>()
            .atmosphere
            .clouds = CloudQuality::Flat;
        app.update();
        let smaller = geometry(&app);
        assert!(smaller.2 < first.2);
        assert_eq!((smaller.1, smaller.3), (first.1, first.3));
        let visibility = |app: &mut App| {
            let world = app.world_mut();
            *world
                .query_filtered::<&Visibility, With<Mesh3d>>()
                .single(world)
                .unwrap()
        };
        app.world_mut()
            .get_mut::<CameraEnvironment>(camera)
            .unwrap()
            .underwater = true;
        app.update();
        assert_eq!(visibility(&mut app), Visibility::Hidden);
        app.world_mut()
            .get_mut::<CameraEnvironment>(camera)
            .unwrap()
            .underwater = false;
        app.update();
        assert_eq!(visibility(&mut app), Visibility::Inherited);
        app.world_mut().insert_resource(SkyColumns::default());
        app.update();
        assert_eq!(visibility(&mut app), Visibility::Hidden);
    }

    /// A shared horizontal readiness decision follows publication, eviction and world edges.
    #[test]
    fn mesh_columns_unlock_only_with_all_in_world_neighbors() {
        let mut columns = SkyColumns::default();
        let heights = open_sky();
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
            columns.evict(last);
            assert!(!columns.meshable.contains(&center));
            assert_eq!(snapshot.bounds(), [SkyHeights::BOTTOM; 2]);
            columns.publish(last, Arc::clone(&heights));
            assert!(columns.meshable.contains(&center));
        }
    }
}
