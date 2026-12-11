//! Biome colors around the local view.

use bevy::prelude::*;
use voxel_chunk::Chunk;
use voxel_render::BiomeMap;

use crate::eye::RenderAnchor;
use voxel_world::Generator;

/// Moves the biome color map with the anchor chunk, so terrain loading around it finds
/// its colors. Packs without biome colors leave the map empty and keep fixed tints.
pub(crate) fn paint_biomes(
    anchor: RenderAnchor<'_, '_>,
    generator: Res<'_, Generator>,
    mut map: ResMut<'_, BiomeMap>,
    mut images: ResMut<'_, Assets<Image>>,
) {
    let terrain = &generator.0;
    let Some(anchor) = anchor.chunk() else {
        return;
    };
    if terrain.config().biome_colors.is_none() {
        return;
    }
    let center = anchor.origin().xz() + Chunk::SIZE / 2;
    map.follow(center, &mut images, |p| {
        terrain
            .biome_colors(p.x, p.y)
            .map_or([[u8::MAX; 3]; 3], Into::into)
    });
}
