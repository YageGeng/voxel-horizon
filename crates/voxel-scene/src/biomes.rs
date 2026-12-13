//! Pair authoritative biome IDs with the loaded palette without generating terrain on a client.
use crate::eye::RenderAnchor;
use bevy::prelude::*;
use voxel_render::{BiomeMap, BiomeWindow};
use voxel_world::ChunkMap;

/// Both network mirrors and local simulations publish the same immutable column metadata.
pub(crate) fn paint_biomes(
    anchor: RenderAnchor<'_, '_>,
    chunks: Res<'_, ChunkMap>,
    generator: Option<Res<'_, voxel_world::Generator>>,
    map: Res<'_, BiomeMap>,
    mut images: ResMut<'_, Assets<Image>>,
    mut window: ResMut<'_, BiomeWindow>,
) {
    // The terrain generator supplies pack configuration only. Local and remote
    // renderers both use the authoritative biome IDs without sampling climate.
    if map.is_changed() || generator.as_ref().is_some_and(|g| g.is_changed()) {
        let palette = generator
            .as_ref()
            .and_then(|g| g.config().biome_colors.as_ref());
        map.set_palette(&mut images, |kind| palette.map(|p| p[kind].into()));
    }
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
