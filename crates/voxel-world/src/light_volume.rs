//! Feeds the colored light volume around the player with the occupancy of the loaded
//! chunks: once as they load or enter the window, and again after every edit.

use bevy::prelude::*;
use voxel_chunk::ChunkPos;
use voxel_render::ColoredLightVolume;

use crate::{ChunkCoord, ChunkData, ChunkMap, StreamingAnchor};

impl ChunkMap {
    /// Moves the window with the player and writes the chunks that entered it, clear where
    /// they have not loaded yet, so the light of the chunk that left their place in the
    /// volume does not linger; then writes the window's chunks generated, loaded or edited
    /// since the last frame.
    pub(crate) fn feed_light_volume(
        volume: Option<ResMut<'_, ColoredLightVolume>>,
        anchor: Query<'_, '_, &GlobalTransform, With<StreamingAnchor>>,
        map: Res<'_, Self>,
        chunks: Query<'_, '_, &ChunkData>,
        changed: Query<'_, '_, (&ChunkCoord, &ChunkData), Changed<ChunkData>>,
    ) {
        let (Some(mut volume), Some(eye)) = (volume, anchor.iter().next())
        else {
            return;
        };
        for chunk in volume.recenter(eye.translation()) {
            let data = map
                .0
                .get(&ChunkPos(chunk))
                .and_then(|e| chunks.get(*e).ok());
            let cells = match data {
                Some(data) => volume.codes().encode(&data.0),
                None => volume.codes().clear_chunk(),
            };
            volume.write_chunk(chunk, cells);
        }
        for (coord, data) in &changed {
            // Encoding costs a pass over the chunk, so chunks outside the window skip it.
            if volume.contains(coord.0.0) {
                let cells = volume.codes().encode(&data.0);
                volume.write_chunk(coord.0.0, cells);
            }
        }
    }
}
