//! Unloading of chunks far from all anchors.

use std::{collections::VecDeque, sync::Arc};

use bevy::prelude::*;
use voxel_chunk::ChunkPos;

use crate::streaming::Streaming;
use crate::{
    ChunkCoord, ChunkData, ChunkMap, ChunkPlanner, DroppedItem, Edited,
    EditedChunks, Unsaved, WorldSave,
};

/// Data to cache when an edited or unsaved chunk leaves the streaming area.
type LoadedChunk<'a> = (
    Entity,
    &'a ChunkCoord,
    Option<&'a ChunkData>,
    (Has<Edited>, Has<Unsaved>),
);

impl ChunkMap {
    /// Leaving a world: despawns its chunks and ground stacks at once, so that the hooks and
    /// observers following them empty the section graph, drop index and stack bins before
    /// the other exit systems run, then starts the remaining streaming records over. The
    /// world must have been saved first; unsaved edits are dropped.
    pub fn leave(world: &mut World) {
        let chunks = std::mem::take(&mut world.resource_mut::<Self>().0);
        let drops: Vec<Entity> = world
            .query_filtered::<Entity, With<DroppedItem>>()
            .iter(world)
            .collect();
        let (chunk_count, drop_count) = (chunks.len(), drops.len());
        for entity in chunks.into_values().chain(drops) {
            world.despawn(entity);
        }
        world.insert_resource(EditedChunks::default());
        world.insert_resource(ChunkPlanner::default());
        let save = world.remove_resource::<WorldSave>();
        tracing::info!(
            "left world {}: despawned {} chunks and {} ground stacks",
            save.as_ref()
                .map_or("without a save", |save| &save.level().name),
            chunk_count,
            drop_count
        );
    }

    /// Evicts chunks beyond every anchor's data radius and unload margin when anchors move.
    /// Edited or unsaved data is cached while needed, including during a pending save.
    pub(crate) fn unload(
        mut commands: Commands<'_, '_>,
        chunks: Query<'_, '_, LoadedChunk<'_>>,
        mut streaming: Streaming<'_>,
        mut swept_for: Local<'_, Vec<ChunkPos>>,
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
        // Radius adjustments alone keep resident data so dragging the view-distance slider
        // can reuse nearby chunks immediately. Anchor removal also counts as movement.
        if streaming.planner.anchors == *swept_for {
            return;
        }
        swept_for.clone_from(&streaming.planner.anchors);
        let keep = ChunkPlanner::data_radius(streaming.config.radius)
            + streaming.config.unload_margin as f32;
        let mut unloaded = 0;
        let saving = streaming.save.is_some();
        for (entity, coord, data, (was_edited, unsaved)) in &chunks {
            if streaming.planner.within_any(coord.0, keep) {
                continue;
            }
            let cached = if saving { unsaved } else { was_edited };
            if cached && let Some(data) = data {
                streaming.edited.0.insert(coord.0, Arc::clone(&data.0));
                // Written entries leave the cache by identity, so a saved world keeps the
                // snapshot it is writing instead of compacting it.
                if !saving && budget != 0 && data.0.may_compact_for_cache() {
                    pending.push_back(coord.0);
                }
            }
            // Despawning drops any running task, which cancels it.
            commands.entity(entity).despawn();
            streaming.map.0.remove(&coord.0);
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
            .init_resource::<EditedChunks>()
            .init_resource::<StreamingConfig>()
            .init_resource::<StreamingStats>()
            .init_resource::<ChunkPlanner>()
            .add_systems(Update, ChunkMap::unload);
        app.world_mut().resource_mut::<ChunkPlanner>().anchors =
            vec![ChunkPos::default()];
        let mut dense = Chunk::Uniform(BlockId::AIR);
        // Exceed even the byte palette to exercise deferred work for dense snapshots.
        for i in 1..=256 {
            dense.set(LocalPos::from_index(i).unwrap(), BlockId(i as u16));
        }
        for i in 1..=256 {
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
