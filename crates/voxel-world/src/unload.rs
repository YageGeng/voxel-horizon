//! Unloading of chunks far from the anchor.

use std::sync::Arc;

use bevy::prelude::*;
use voxel_chunk::ChunkPos;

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
        mut swept_for: Local<'_, Option<ChunkPos>>,
    ) {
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
