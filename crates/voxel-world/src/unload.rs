//! Unloading of chunks far from the anchor.

use std::{collections::VecDeque, sync::Arc};

use bevy::prelude::*;
use voxel_chunk::ChunkPos;

use crate::streaming::Streaming;
use crate::{
    ChunkCoord, ChunkData, ChunkMap, ChunkPlanner, DroppedItem, Edited,
    EditedChunks, Unsaved, WorldSave,
};

/// A loaded chunk as the sweep sees it: its data to cache if edited or unsaved, and its
/// visibility.
type LoadedChunk<'a> = (
    Entity,
    &'a ChunkCoord,
    Option<&'a ChunkData>,
    (Has<Edited>, Has<Unsaved>),
    Option<&'a mut Visibility>,
);

impl ChunkMap {
    /// Leaving a world: despawns its chunks and ground stacks at once, so that the hooks and
    /// observers following them empty the section graph, drop index and stack bins before
    /// the other exit systems run, then starts the remaining streaming records over. The
    /// world must have been saved first; unsaved edits are dropped.
    pub(crate) fn leave(world: &mut World) {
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
        world.insert_resource(crate::sky::SkyColumns::default());
        let save = world.remove_resource::<WorldSave>();
        tracing::info!(
            "left world {}: despawned {} chunks and {} ground stacks",
            save.as_ref()
                .map_or("without a save", |save| &save.level().name),
            chunk_count,
            drop_count
        );
    }

    /// Despawns chunks beyond the data radius plus `unload_margin` once the anchor enters
    /// another chunk, cancelling their tasks; edited chunks keep their data in
    /// `EditedChunks`, and so do unsaved ones while a world is saved, until their write
    /// finishes. Kept chunks beyond the view radius are hidden, so the view ends at the
    /// chosen distance as soon as it changes.
    pub(crate) fn unload(
        mut commands: Commands<'_, '_>,
        mut chunks: Query<'_, '_, LoadedChunk<'_>>,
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
        // Distances only change when the anchor enters another chunk or the radius
        // changes. (The planner resource itself changes every frame as its queue drains.)
        let moved = streaming.planner.anchor != *swept_for;
        if !moved && !streaming.config.is_changed() {
            return;
        }
        *swept_for = streaming.planner.anchor;
        let keep = ChunkPlanner::data_radius(streaming.config.radius)
            + streaming.config.unload_margin as f32;
        let radius = streaming.config.radius as f32;
        let mut unloaded = 0;
        let saving = streaming.save.is_some();
        for (entity, coord, data, (was_edited, unsaved), visibility) in
            &mut chunks
        {
            // A new radius alone only hides and shows. Unloading waits for the anchor to
            // move, so dragging the slider past its final value drops nothing it reloads.
            if !moved || streaming.planner.within(coord.0, keep) {
                if let Some(mut visibility) = visibility {
                    visibility.set_if_neq(
                        if streaming.planner.within(coord.0, radius) {
                            Visibility::Inherited
                        } else {
                            Visibility::Hidden
                        },
                    );
                }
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

    /// A new radius replans the load queue and hides chunks past the view at once; a round
    /// trip keeps every chunk, and far ones unload once the anchor moves.
    #[test]
    fn a_new_radius_hides_at_once_and_unloads_once_the_anchor_moves() {
        let mut app = App::new();
        app.init_resource::<ChunkMap>()
            .init_resource::<crate::sky::SkyColumns>()
            .init_resource::<EditedChunks>()
            .init_resource::<StreamingConfig>()
            .init_resource::<StreamingStats>()
            .init_resource::<ChunkPlanner>()
            .add_systems(
                Update,
                (ChunkPlanner::plan, ChunkMap::unload).chain(),
            );
        let anchor = app
            .world_mut()
            .spawn((
                crate::StreamingAnchor,
                GlobalTransform::from_translation(Vec3::splat(16.)),
            ))
            .id();
        let chunks = [ChunkPos(IVec3::X * 6), ChunkPos(IVec3::X * 10)];
        let entities = chunks.map(|pos| {
            let entity = app
                .world_mut()
                .spawn((ChunkCoord(pos), Visibility::default()))
                .id();
            app.world_mut()
                .resource_mut::<ChunkMap>()
                .0
                .insert(pos, entity);
            entity
        });
        // Whether each chunk is still loaded and shown.
        let state = |app: &App| {
            entities
                .map(|entity| app.world().get::<Visibility>(entity).copied())
        };
        app.update();
        let wide = app.world().resource::<ChunkPlanner>().queue.len();
        let shown = Some(Visibility::Inherited);
        let hidden = Some(Visibility::Hidden);
        assert_eq!(state(&app), [shown, shown]);
        app.world_mut().resource_mut::<StreamingConfig>().radius = 4;
        app.update();
        assert!(app.world().resource::<ChunkPlanner>().queue.len() < wide);
        assert_eq!(state(&app), [hidden, hidden]);
        app.world_mut().resource_mut::<StreamingConfig>().radius = 12;
        app.update();
        assert_eq!(state(&app), [shown, shown]);
        // At radius 4 chunks stay loaded up to 8.5 chunks away; one step west puts the far
        // chunk 11 away and the near one 7.
        app.world_mut().resource_mut::<StreamingConfig>().radius = 4;
        app.update();
        *app.world_mut().get_mut::<GlobalTransform>(anchor).unwrap() =
            GlobalTransform::from_translation(Vec3::new(-16., 16., 16.));
        app.update();
        assert_eq!(state(&app), [hidden, None]);
        assert!(
            !app.world()
                .resource::<ChunkMap>()
                .0
                .contains_key(&chunks[1])
        );
    }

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
