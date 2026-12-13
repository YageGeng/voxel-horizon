//! Share worker-produced climate data with the renderer and replication.
use crate::{ChunkCoord, ChunkData, ChunkMap, Generator};
use bevy::{
    prelude::*,
    tasks::{AsyncComputeTaskPool, Task, futures::check_ready},
};
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};
use voxel_chunk::{BiomeTile, ChunkPos};

/// Usually the first layer already warmed the tile. Entirely saved stacks may need a cache miss.
#[derive(Default, Resource)]
pub(crate) struct BiomeJobs {
    waiting: HashSet<IVec2>,
    running: HashMap<IVec2, Task<Arc<BiomeTile>>>,
}

impl BiomeJobs {
    /// Capture a shared reference once per stack. Never run erosion on the main thread.
    pub(crate) fn publish(
        mut jobs: ResMut<'_, Self>,
        mut map: ResMut<'_, ChunkMap>,
        generator: Res<'_, Generator>,
        added: Query<'_, '_, &ChunkCoord, Added<ChunkData>>,
    ) {
        jobs.running.retain(|&key, task| {
            if map.0.column_len(key) == 0 || map.0.biomes(key).is_some() {
                return false;
            }
            if let Some(tile) = check_ready(task) {
                map.0.set_biomes(key, tile);
                return false;
            }
            true
        });
        for coord in &added {
            let key = coord.0.0.xz();
            if map.0.biomes(key).is_some() {
                continue;
            }
            if let Some(tile) = generator.0.resident_tile((key.x, key.y)) {
                map.0.set_biomes(key, tile);
            } else if map.0.ready(key) && !jobs.running.contains_key(&key) {
                jobs.waiting.insert(key);
            }
        }
    }

    /// Charge recovery against the same adaptive worker ceiling as normal generation.
    /// Give ordinary layers most of a large pool and allow a single slot to make progress.
    pub(crate) fn schedule(
        &mut self,
        map: &ChunkMap,
        generator: &Generator,
        free: usize,
    ) -> usize {
        let Self { running, waiting } = self;
        let capacity = free.min(8).saturating_sub(running.len());
        for key in waiting
            .extract_if(|_| true)
            .filter(|&key| {
                map.0.ready(key)
                    && map.0.biomes(key).is_none()
                    && ChunkPos(IVec3::new(key.x, 0, key.y)).in_world()
            })
            .take(capacity)
        {
            let terrain = Arc::clone(&generator.0);
            running.insert(
                key,
                AsyncComputeTaskPool::get().spawn(async move {
                    terrain
                        .biome_tile(ChunkPos(IVec3::new(key.x, 0, key.y)))
                        .expect("validated world coordinates")
                }),
            );
        }
        running.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use voxel_assets::ContentRules;

    /// A mass restore cannot claim a separate worker pool, including on a one-slot server.
    #[test]
    fn recovery_uses_only_unoccupied_generation_slots() {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins);
        app.finish();
        let rules = ContentRules::load_dir(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/content"),
        )
        .expect("pack");
        let generator =
            Generator::from_settings(&rules.worldgen, &rules.blocks.0, None)
                .expect("generator");
        let mut jobs = BiomeJobs::default();
        let mut map = ChunkMap::default();
        for x in 0..4 {
            for y in ChunkPos::MIN_Y..ChunkPos::MAX_Y {
                map.0
                    .insert(ChunkPos(IVec3::new(x, y, 0)), Entity::PLACEHOLDER);
            }
            jobs.waiting.insert(IVec2::X * x);
        }
        assert_eq!(jobs.schedule(&map, &generator, 0), 0);
        assert_eq!(jobs.waiting.len(), 4);
        assert_eq!(jobs.schedule(&map, &generator, 1), 1);
        assert_eq!(jobs.schedule(&map, &generator, 1), 1);
        assert_eq!(jobs.waiting.len(), 3);
        // Existing jobs count against the budget until their results have been collected.
        assert_eq!(jobs.schedule(&map, &generator, 2), 2);
        assert_eq!(jobs.waiting.len(), 2);
    }
}
