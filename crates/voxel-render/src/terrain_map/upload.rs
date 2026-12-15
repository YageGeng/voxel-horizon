//! Hand changed biome and relief patches to the renderer without modifying entire assets.
use super::{BiomeMap, BiomeTile, BiomeWindow, HeightMap, HeightPatch, height};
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

/// One complete 2D layer, shared across camera weather and terrain arrays.
/// Keep the handle alive until the render world has received the image.
#[derive(Clone, Message)]
pub struct ImageLayer {
    image: Handle<Image>,
    layer: u32,
    pixels: Arc<[u8]>,
}

impl ImageLayer {
    /// Preserve a matching CPU copy on device recreation, without notifying
    /// Bevy to rebuild every layer or invalidate any material bind groups.
    pub fn replace(
        images: &mut Assets<Image>,
        image: &Handle<Image>,
        layer: u32,
        pixels: &[u8],
    ) -> Self {
        let target =
            images.get_mut_untracked(image).expect("allocated texture");
        let bytes = target.data.as_mut().expect("texture backing");
        let length = bytes.len()
            / target.texture_descriptor.size.depth_or_array_layers as usize;
        let start = length * layer as usize;
        bytes
            .get_mut(start..start + length)
            .expect("allocated layer")
            .copy_from_slice(pixels);
        Self {
            image: image.clone(),
            layer,
            pixels: Arc::from(pixels),
        }
    }

    /// Upload only the dirty layer, retrying if Bevy is still preparing the GPU texture.
    fn upload(
        &self,
        images: &RenderAssets<GpuImage>,
        queue: &RenderQueue,
    ) -> bool {
        let Some(image) = images.get(&self.image) else {
            return false;
        };
        let size = image.texture.size();
        queue.write_texture(
            TexelCopyTextureInfo {
                texture: &image.texture,
                mip_level: 0,
                origin: Origin3d {
                    x: 0,
                    y: 0,
                    z: self.layer,
                },
                aspect: TextureAspect::All,
            },
            &self.pixels,
            TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(self.pixels.len() as u32 / size.height),
                rows_per_image: Some(size.height),
            },
            Extent3d {
                depth_or_array_layers: 1,
                ..size
            },
        );
        true
    }
}

/// Keep the newest content for each wrapped slot until its image has reached the GPU.
#[derive(Default)]
struct Patches<const BYTES: usize> {
    image: Option<AssetId<Image>>,
    slots: HashMap<UVec2, Arc<[u8; BYTES]>>,
}

#[derive(Default, Resource)]
struct PendingUploads {
    biomes: Patches<{ BiomeMap::PATCH_BYTES }>,
    heights: Patches<{ height::BYTES }>,
    layers: HashMap<(AssetId<Image>, u32), ImageLayer>,
}

/// Prepare after Bevy's image upload and before the first pass samples the terrain.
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
    /// Extract only changed CPU windows. The relief map exists only on rendering clients.
    fn extract(
        window: Extract<'_, '_, Option<Res<'_, BiomeWindow>>>,
        heights: Extract<'_, '_, Option<Res<'_, HeightMap>>>,
        mut pending: ResMut<'_, Self>,
        mut layers: Extract<'_, '_, MessageReader<'_, '_, ImageLayer>>,
    ) {
        // An in-flight replacement supersedes any previous unsent write to its slot.
        for layer in layers.read() {
            pending
                .layers
                .insert((layer.image.id(), layer.layer), layer.clone());
        }
        if let Some(window) = window.as_ref().filter(|w| w.is_changed()) {
            pending
                .biomes
                .collect(window.stamp.map(|(_, _, id)| id), &window.patches);
        }
        if let Some(map) = heights.as_ref().filter(|m| m.is_changed()) {
            pending.heights.collect(Some(map.image.id()), &map.patches);
        }
    }

    /// Biome IDs are one byte each. The height patch also carries the canopy and validity.
    fn write(
        mut pending: ResMut<'_, Self>,
        images: Res<'_, RenderAssets<GpuImage>>,
        queue: Res<'_, RenderQueue>,
    ) {
        pending
            .layers
            .retain(|_, layer| !layer.upload(&images, &queue));
        pending
            .biomes
            .upload(&images, &queue, BiomeTile::SIDE as u32);
        pending
            .heights
            .upload(&images, &queue, HeightPatch::SIDE as u32);
    }
}

impl<const BYTES: usize> Patches<BYTES> {
    /// Replacing the image invalidates queued patches referring to the old world.
    fn collect(
        &mut self,
        image: Option<AssetId<Image>>,
        patches: &[(UVec2, Arc<[u8; BYTES]>)],
    ) {
        if image != self.image {
            self.slots.clear();
            self.image = image;
        }
        for (origin, data) in patches {
            self.slots.insert(*origin, Arc::clone(data));
        }
    }

    /// Drain each slot once, after the initial upload of its target texture.
    fn upload(
        &mut self,
        images: &RenderAssets<GpuImage>,
        queue: &RenderQueue,
        side: u32,
    ) {
        if self.slots.is_empty() {
            return;
        }
        let Some(image) = self.image.and_then(|id| images.get(id)) else {
            return;
        };
        for (origin, data) in self.slots.drain() {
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
                    bytes_per_row: Some(BYTES as u32 / side),
                    rows_per_image: Some(side),
                },
                Extent3d {
                    width: side,
                    height: side,
                    depth_or_array_layers: 1,
                },
            );
        }
    }
}
