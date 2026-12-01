//! Unloading of chunks far from the anchor.

use std::{collections::VecDeque, sync::Arc};

use bevy::prelude::*;
use voxel_chunk::{Chunk, ChunkPos};

use crate::streaming::Streaming;
use crate::{ChunkCoord, ChunkData, ChunkMap, ChunkPlanner, Edited};

impl ChunkMap {
    /// Despawns chunks beyond the data radius plus `unload_margin`, cancelling their
    /// tasks; edited chunks keep their data in `EditedChunks`.
    pub(crate) fn unload(
        mut commands: Commands<'_, '_>,
        chunks: Query<
            '_,
            '_,
            (Entity, &ChunkCoord, Option<&ChunkData>, Has<Edited>),
        >,
        mut streaming: Streaming<'_>,
        mut sky: ResMut<'_, crate::sky::SkyColumns>,
        mut swept_for: Local<'_, Option<ChunkPos>>,
        mut pending: Local<'_, VecDeque<ChunkPos>>,
    ) {
        // Look up the current cache entry at execution time. Reloads remove it immediately,
        // so deferred work never writes an old snapshot back over a live edit.
        let budget = streaming.config.cache_compactions_per_frame;
        let count = budget.min(pending.len());
        for pos in pending.drain(..count) {
            if let Some(data) = streaming.edited.0.get_mut(&pos) {
                *data = data.compact_for_cache();
            }
        }
        // Distances only change when the anchor enters another chunk. (The
        // planner resource itself changes every frame as its queue drains.)
        if streaming.planner.anchor == *swept_for {
            return;
        }
        *swept_for = streaming.planner.anchor;
        let keep = ChunkPlanner::data_radius(streaming.config.radius)
            + streaming.config.unload_margin as f32;
        let mut unloaded = 0;
        for (entity, coord, data, was_edited) in &chunks {
            if streaming.planner.within(coord.0, keep) {
                continue;
            }
            if was_edited && let Some(data) = data {
                streaming.edited.0.insert(coord.0, Arc::clone(&data.0));
                if budget != 0 && matches!(data.0.as_ref(), Chunk::Dense(_)) {
                    pending.push_back(coord.0);
                }
            }
            // Despawning drops any running task, which cancels it.
            commands.entity(entity).despawn();
            streaming.map.0.remove(&coord.0);
            sky.unload(coord.0);
            unloaded += 1;
        }
        if unloaded > 0 {
            streaming.stats.unloaded += unloaded;
            tracing::debug!("unloaded {} chunks", unloaded);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{EditedChunks, StreamingConfig, StreamingStats};
    use std::sync::Arc;
    use voxel_block::BlockId;
    use voxel_chunk::{Chunk, LocalPos};

    /// A burst of unloads releases entities immediately and drains dense cache work across stationary frames.
    #[test]
    fn bulk_unload_defers_compaction_and_skips_reloaded_chunks() {
        let mut app = App::new();
        app.init_resource::<ChunkMap>()
            .init_resource::<crate::sky::SkyColumns>()
            .init_resource::<EditedChunks>()
            .init_resource::<StreamingConfig>()
            .init_resource::<StreamingStats>()
            .init_resource::<ChunkPlanner>()
            .add_systems(Update, ChunkMap::unload);
        app.world_mut().resource_mut::<ChunkPlanner>().anchor =
            Some(ChunkPos::default());
        let mut dense = Chunk::Uniform(BlockId::AIR);
        for i in 1..=16 {
            dense.set(LocalPos::from_index(i).unwrap(), BlockId(i as u16));
        }
        for i in 1..=16 {
            dense.set(LocalPos::from_index(i).unwrap(), BlockId::AIR);
        }
        let snapshot = Arc::new(dense);
        for x in 100..132 {
            let pos = ChunkPos(IVec3::X * x);
            let entity = app
                .world_mut()
                .spawn((
                    ChunkCoord(pos),
                    ChunkData(Arc::clone(&snapshot)),
                    Edited,
                ))
                .id();
            app.world_mut()
                .resource_mut::<ChunkMap>()
                .0
                .insert(pos, entity);
        }
        app.update();
        assert!(app.world().resource::<ChunkMap>().0.is_empty());
        let mut cache = app.world_mut().resource_mut::<EditedChunks>();
        assert_eq!(cache.0.len(), 32);
        // Simulate dispatch taking an entry before its queued compaction runs.
        let skipped = ChunkPos(IVec3::X * 103);
        let restored = cache.0.remove(&skipped).unwrap();
        let budget = app
            .world()
            .resource::<StreamingConfig>()
            .cache_compactions_per_frame;
        let mut previous = 0;
        for _ in 0..32 {
            app.update();
            let compacted = app
                .world()
                .resource::<EditedChunks>()
                .0
                .values()
                .filter(|c| c.uniform() == Some(BlockId::AIR))
                .count();
            assert!(compacted - previous <= budget);
            previous = compacted;
        }
        let cache = app.world().resource::<EditedChunks>();
        assert!(!cache.0.contains_key(&skipped));
        assert!(Arc::ptr_eq(&restored, &snapshot));
        assert!(cache.0.values().all(|c| c.uniform() == Some(BlockId::AIR)));
    }
}
