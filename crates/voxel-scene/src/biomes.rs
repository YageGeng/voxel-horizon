//! Present authoritative colors without enabling world generation on a client.
use crate::eye::RenderAnchor;
use bevy::prelude::*;
use voxel_render::{BiomeMap, BiomeWindow};
use voxel_world::ChunkMap;

/// Both network mirrors and local simulations publish the same immutable column metadata.
pub(crate) fn paint_biomes(
    anchor: RenderAnchor<'_, '_>,
    chunks: Res<'_, ChunkMap>,
    map: Res<'_, BiomeMap>,
    mut images: ResMut<'_, Assets<Image>>,
    mut window: ResMut<'_, BiomeWindow>,
) {
    if let Some(anchor) = anchor.chunk() {
        window.follow(
            anchor.0.xz(),
            chunks.0.biome_changes(),
            &map,
            &mut images,
            |key| chunks.0.biomes(key),
        );
    }
}

/// Never reuse a prior world's tint map when joining the same coordinates again.
pub(crate) fn clear(
    mut window: ResMut<'_, BiomeWindow>,
    map: Option<Res<'_, BiomeMap>>,
    mut images: Option<ResMut<'_, Assets<Image>>>,
) {
    *window = BiomeWindow::default();
    if let (Some(map), Some(images)) = (map, images.as_mut())
        && let Some(mut image) = images.get_mut(&map.image)
        && let Some(pixels) = image.data.as_mut()
    {
        pixels.fill(0);
    }
}
