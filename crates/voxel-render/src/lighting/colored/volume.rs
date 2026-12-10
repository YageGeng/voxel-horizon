//! The colored light volume's image and placement, as the voxel materials bind them: the
//! flooded light at 115 and 116, and where the volume lies at 117.

use bevy::asset::RenderAssetUsages;
use bevy::image::{
    ImageAddressMode, ImageFilterMode, ImageSampler, ImageSamplerDescriptor,
};
use bevy::prelude::*;
use bevy::render::render_resource::{
    Extent3d, TextureDimension, TextureFormat, TextureUsages,
};
use bevy::render::storage::ShaderBuffer;

use voxel_chunk::Chunk;

use super::ColoredLightVolume;
use crate::material::VoxelMaterialStores;
use crate::{ItemMaterials, VoxelMaterials};

/// The flooded light image the voxel materials bind while colored light is on, and the
/// buffer telling them where the volume lies.
#[derive(Clone, Debug, Resource)]
pub struct ColoredLightImage {
    /// `{ center, extent }` of the volume in world blocks; a zero extent while off, which
    /// leaves block light its warm color.
    pub(crate) params: Handle<ShaderBuffer>,
    /// The light the render world floods, in texture axes world x, z, y; none while off.
    pub(crate) image: Option<Handle<Image>>,
    /// The center and extent last written to `params`.
    placed: Option<(IVec3, UVec3)>,
}

impl ColoredLightImage {
    /// Format of the flooded light: RGB light values, which only their hue is read from.
    pub(crate) const FORMAT: TextureFormat = TextureFormat::Rgba16Float;

    /// No volume yet: a zero placement, at its full size, so later writes keep bind groups
    /// valid.
    pub(crate) fn new(buffers: &mut Assets<ShaderBuffer>) -> Self {
        let mut buffer =
            ShaderBuffer::new(vec![Vec4::ZERO; 2], RenderAssetUsages::all());
        buffer.label = "voxel colored light volume".into();
        Self {
            params: buffers.add(buffer),
            image: None,
            placed: None,
        }
    }

    /// An uninitialized light image of `extent` cells (world x, y, z), laid out with world
    /// y last like chunk storage, sampled linearly and wrapping like the volume's addressing.
    fn image(extent: UVec3) -> Image {
        let mut image = Image::new_uninit(
            Extent3d {
                width: extent.x,
                height: extent.z,
                depth_or_array_layers: extent.y,
            },
            TextureDimension::D3,
            Self::FORMAT,
            RenderAssetUsages::RENDER_WORLD,
        );
        image.texture_descriptor.label = Some("colored light");
        image.texture_descriptor.usage =
            TextureUsages::TEXTURE_BINDING | TextureUsages::STORAGE_BINDING;
        image.sampler = ImageSampler::Descriptor(ImageSamplerDescriptor {
            address_mode_u: ImageAddressMode::Repeat,
            address_mode_v: ImageAddressMode::Repeat,
            address_mode_w: ImageAddressMode::Repeat,
            mag_filter: ImageFilterMode::Linear,
            min_filter: ImageFilterMode::Linear,
            ..default()
        });
        image
    }

    /// Follows the volume: makes an image of its extent and binds it to every voxel
    /// material, or unbinds it once the volume is gone, and writes where the volume lies
    /// whenever that changes.
    pub(crate) fn follow(
        mut this: ResMut<'_, Self>,
        volume: Option<Res<'_, ColoredLightVolume>>,
        mut images: ResMut<'_, Assets<Image>>,
        mut buffers: ResMut<'_, Assets<ShaderBuffer>>,
        materials: (Res<'_, VoxelMaterials>, Res<'_, ItemMaterials>),
        mut stores: VoxelMaterialStores<'_>,
    ) {
        let extent = volume.as_ref().map(|volume| volume.extent());
        let bound = this
            .image
            .as_ref()
            .and_then(|image| images.get(image))
            .map(|image| image.texture_descriptor.size);
        let wanted = extent.map(|e| Extent3d {
            width: e.x,
            height: e.z,
            depth_or_array_layers: e.y,
        });
        if bound != wanted {
            this.image = extent.map(|extent| images.add(Self::image(extent)));
            let (terrain, items) = &materials;
            terrain.set_light_volume(&mut stores.terrain, this.image.clone());
            items.set_light_volume(&mut stores.items, this.image.clone());
            tracing::info!("colored light image now {:?}", extent);
        }
        let placed = volume.as_ref().and_then(|volume| {
            Some((volume.corner()? * Chunk::SIZE, volume.extent()))
        });
        if placed != this.placed {
            this.placed = placed;
            let (center, extent) = placed
                .map_or((Vec3::ZERO, Vec3::ZERO), |(center, extent)| {
                    (center.as_vec3(), extent.as_vec3())
                });
            if let Some(mut buffer) = buffers.get_mut(&this.params) {
                buffer.clear();
                buffer.extend(center.extend(0.).to_array());
                buffer.extend(extent.extend(0.).to_array());
            }
        }
    }
}
