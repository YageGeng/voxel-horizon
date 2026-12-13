//! Hand changed biome patches to the render thread without modifying the entire image asset.
use super::{BiomeMap, BiomeTile, BiomeWindow};
use bevy::prelude::*;
use bevy::render::{
    Extract, ExtractSchedule, Render, RenderSystems,
    render_asset::RenderAssets,
    render_resource::{
        Extent3d, Origin3d, TexelCopyBufferLayout, TexelCopyTextureInfo,
        TextureAspect,
    },
    renderer::RenderQueue,
    texture::GpuImage,
};
use std::{collections::HashMap, sync::Arc};

/// Retain the newest content for each wrapped slot until the image has reached the GPU.
#[derive(Default, Resource)]
struct PendingUploads {
    image: Option<AssetId<Image>>,
    slots: HashMap<UVec2, Arc<[u8; BiomeMap::PATCH_BYTES]>>,
}

/// Prepare after Bevy's image upload and before the first pass samples the terrain palette.
pub(crate) fn register(render: &mut SubApp) {
    render
        .init_resource::<PendingUploads>()
        .add_systems(ExtractSchedule, PendingUploads::extract)
        .add_systems(
            Render,
            PendingUploads::write.in_set(RenderSystems::PrepareResources),
        );
}

impl PendingUploads {
    /// A new image, or leaving a world, invalidates every pending patch for the old binding.
    fn extract(
        window: Extract<'_, '_, Option<Res<'_, BiomeWindow>>>,
        mut pending: ResMut<'_, Self>,
    ) {
        let Some(window) = window.as_ref() else {
            return;
        };
        if !window.is_changed() {
            return;
        }
        let image = window.stamp.map(|(_, _, id)| id);
        if image != pending.image {
            pending.slots.clear();
            pending.image = image;
        }
        for (origin, data) in &window.patches {
            pending.slots.insert(*origin, Arc::clone(data));
        }
    }

    /// A single write covers the grass, leaf and water layers at this column's texel origin.
    fn write(
        mut pending: ResMut<'_, Self>,
        images: Res<'_, RenderAssets<GpuImage>>,
        queue: Res<'_, RenderQueue>,
    ) {
        if pending.slots.is_empty() {
            return;
        }
        let Some(image) = pending.image.and_then(|id| images.get(id)) else {
            return;
        };
        let side = BiomeTile::SIDE as u32;
        for (origin, data) in pending.slots.drain() {
            queue.write_texture(
                TexelCopyTextureInfo {
                    texture: &image.texture,
                    mip_level: 0,
                    origin: Origin3d {
                        x: origin.x,
                        y: origin.y,
                        z: 0,
                    },
                    aspect: TextureAspect::All,
                },
                &data[..],
                TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(side * BiomeMap::TEXEL as u32),
                    rows_per_image: Some(side),
                },
                Extent3d {
                    width: side,
                    height: side,
                    depth_or_array_layers: BiomeMap::LAYERS as u32,
                },
            );
        }
    }
}
