//! Unloading of chunks far from all anchors.

use std::{collections::VecDeque, sync::Arc};

use bevy::platform::collections::HashSet;
use bevy::prelude::*;
use voxel_chunk::ChunkPos;

use crate::streaming::Streaming;
use crate::{
    ChunkCoord, ChunkData, ChunkMap, ChunkPlanner, DroppedItem, Edited,
    EditedChunks, FluidTicks, GenTask, Unsaved, WorldSave,
};

/// Data to cache when an edited or unsaved chunk leaves the streaming area.
type LoadedChunk<'a> = (&'a ChunkData, Has<Edited>, Has<Unsaved>);

/// Retire obsolete terrain over multiple updates, independent of future anchor movement.
#[derive(Default)]
pub(crate) struct Evictions {
    swept_for: Vec<crate::components::AnchorView>,
    columns: Vec<IVec2>,
    compactions: VecDeque<ChunkPos>,
}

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
        // No asynchronous metadata recovery may cross a world boundary.
        world.insert_resource(crate::biomes::BiomeJobs::default());
        // This is the single world boundary for local play, remote disconnects
        // and cancelled joins after Welcome. Reset surveys with their results.
        world.insert_resource(crate::landmarks::LandmarkJobs::default());
        world.insert_resource(crate::Landmarks::default());
        // Birth slots and long-term records belong only to the world being left.
        world.insert_resource(crate::Animals::default());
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
    /// Cache edits and retire only fluid ticks that generation can reconstruct.
    pub(crate) fn unload(
        mut commands: Commands<'_, '_>,
        chunks: Query<'_, '_, LoadedChunk<'_>>,
        mut streaming: Streaming<'_>,
        generating: Query<'_, '_, &ChunkCoord, With<GenTask>>,
        mut evictions: Local<'_, Evictions>,
        mut ticks: ResMut<'_, FluidTicks>,
    ) {
        if streaming.planner.is_added() {
            // A new world can start at the same coordinates as the previous one.
            *evictions = Evictions::default();
        }
        let budget = streaming.config.cache_compactions_per_frame;
        let count = budget.min(evictions.compactions.len());
        for pos in evictions.compactions.drain(..count) {
            if let Some(data) = streaming.edited.0.get_mut(&pos) {
                *data = data.compact_for_cache();
            }
        }
        let margin = streaming.config.unload_margin;
        let limit = streaming
            .planner
            .allowance(streaming.config.unloads_per_frame);
        let mut unloaded = 0;
        // Only movement starts a new sweep. A radius change alone retains reusable chunks.
        if streaming.planner.anchors != evictions.swept_for {
            // Cancel obsolete jobs before retiring resident data so the destination gets slots now.
            for coord in &generating {
                if unloaded >= limit {
                    break;
                }
                if !streaming.planner.covers_column(coord.0.0.xz(), margin)
                    && let Some(entity) = streaming.map.0.remove(&coord.0)
                {
                    commands.entity(entity).despawn();
                    unloaded += 1;
                }
            }
            evictions.swept_for.clone_from(&streaming.planner.anchors);
            evictions.columns.clear();
            evictions.columns.extend(
                streaming.map.0.columns().filter(|&key| {
                    !streaming.planner.covers_column(key, margin)
                }),
            );
        }
        let saving = streaming.save.is_some();
        // Filter the queues once per batch, even if movement retires many whole columns.
        let mut regenerated = HashSet::default();
        while unloaded < limit {
            let Some(&key) = evictions.columns.last() else {
                break;
            };
            // Enlarging the view can rescue a column even if no anchor moved.
            if streaming.planner.covers_column(key, margin) {
                evictions.columns.pop();
                continue;
            }
            for pos in streaming.map.0.column(key).take(limit - unloaded) {
                let Some(entity) = streaming.map.0.remove(&pos) else {
                    continue;
                };
                if let Ok((data, edited, unsaved)) = chunks.get(entity) {
                    // A saved edit still needs its ticks even after its dirty flag clears.
                    let cache = if saving { unsaved } else { edited };
                    if !edited && !cache {
                        regenerated.insert(pos);
                    }
                    if cache {
                        // Take the latest snapshot and keep it live until written.
                        streaming.edited.0.insert(pos, Arc::clone(&data.0));
                        if !saving
                            && budget != 0
                            && data.0.may_compact_for_cache()
                        {
                            evictions.compactions.push_back(pos);
                        }
                    }
                }
                commands.entity(entity).despawn();
                unloaded += 1;
            }
            if streaming.map.0.column_len(key) == 0 {
                evictions.columns.pop();
            }
        }
        ticks.discard_unedited(&regenerated);
        if unloaded > 0 {
            streaming.stats.unloaded += unloaded as u64;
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

    /// A burst of unloads drains dense cache work across stationary frames even with idle water.
    #[test]
    fn bulk_unload_defers_compaction_and_skips_reloaded_chunks() {
        let mut app = App::new();
        app.init_resource::<ChunkMap>()
            .init_resource::<FluidTicks>()
            .init_resource::<EditedChunks>()
            .init_resource::<StreamingConfig>()
            .init_resource::<StreamingStats>()
            .init_resource::<ChunkPlanner>()
            .add_systems(Update, ChunkMap::unload);
        app.world_mut().resource_mut::<ChunkPlanner>().anchors =
            vec![ChunkPos::default().into()];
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
