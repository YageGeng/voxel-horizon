//! A moving relief map for shadows beyond the detailed directional cascades.
//! Each resident tile occupies one disjoint 64 by 64 window. Zero alpha
//! invalidates an evicted window before a wrapped address can see stale hills.
use super::{
    Assets, Extent3d, Handle, Image, RenderAssetUsages, TextureDimension,
    TextureFormat,
};
use bevy::image::{
    ImageAddressMode, ImageFilterMode, ImageSampler, ImageSamplerDescriptor,
};
use bevy::prelude::{IVec2, Resource, UVec2};
use std::sync::Arc;
use typed_builder::TypedBuilder;

const CHANNELS: usize = 4;
pub(super) const BYTES: usize =
    HeightPatch::SIDE * HeightPatch::SIDE * CHANNELS;

/// The worker transfers the packed tile directly to the upload queue.
pub struct HeightPatch {
    pixels: Arc<[u8; BYTES]>,
    // Track the highest possible filtered blocker while packing this tile.
    peak: i32,
}

impl HeightPatch {
    pub const STEP: usize = 4;
    pub const SIDE: usize = 64;
    // Match the shader's invalid sample, below all representable elevations.
    const EMPTY: i32 = -512;
}

impl FromIterator<(i32, u8)> for HeightPatch {
    /// Store signed surface heights as a biased little-endian pair alongside
    /// the canopy thickness. Missing samples, including invalid heights, stay clear.
    fn from_iter<T: IntoIterator<Item = (i32, u8)>>(source: T) -> Self {
        let mut pixels = [0u8; BYTES];
        let mut peak = Self::EMPTY;
        for (pixel, (height, canopy)) in
            pixels.as_chunks_mut::<CHANNELS>().0.iter_mut().zip(source)
        {
            if let Ok(code) = u16::try_from(height.saturating_add(256)) {
                let [lo, hi] = code.to_le_bytes();
                *pixel = [lo, hi, canopy, 255];
                // A filtered sum of terrain and canopy cannot exceed the
                // highest such sum in the contributing texels.
                peak = peak.max(height + i32::from(canopy));
            }
        }
        Self {
            pixels: Arc::new(pixels),
            peak,
        }
    }
}

/// The image is shared by the voxel and distant materials. Changes are
/// rectangular texture writes and never cause a whole-image upload per frame.
#[derive(Resource, TypedBuilder)]
pub struct HeightMap {
    pub image: Handle<Image>,
    pub(super) patches: Vec<(UVec2, Arc<[u8; BYTES]>)>,
    empty: Arc<[u8; BYTES]>,
    // Reuse the texture's wrapped addresses on both replacement and eviction.
    peaks: [i32; HeightMap::TILES * HeightMap::TILES],
}

impl HeightMap {
    /// Twenty tiles cover the 4096-block diameter plus the unload apron, even off center.
    pub const TILES: usize = 20;
    const SIZE: usize = Self::TILES * HeightPatch::SIDE;

    /// A new world starts without occluders until the corresponding jobs complete.
    pub fn new(images: &mut Assets<Image>) -> Self {
        let mut image = Image::new_fill(
            Extent3d {
                width: Self::SIZE as u32,
                height: Self::SIZE as u32,
                depth_or_array_layers: 1,
            },
            TextureDimension::D2,
            &[0; CHANNELS],
            TextureFormat::Rgba8Unorm,
            RenderAssetUsages::default(),
        );
        // Linear filtering commutes with the weighted decoding of the height
        // bytes. Repeat also blends the last tile into the first at the origin.
        image.sampler = ImageSampler::Descriptor(ImageSamplerDescriptor {
            address_mode_u: ImageAddressMode::Repeat,
            address_mode_v: ImageAddressMode::Repeat,
            mag_filter: ImageFilterMode::Linear,
            min_filter: ImageFilterMode::Linear,
            ..Default::default()
        });
        Self::builder()
            .image(images.add(image))
            .patches(Vec::new())
            .empty(Arc::new([0; BYTES]))
            .peaks([HeightPatch::EMPTY; Self::TILES * Self::TILES])
            .build()
    }

    /// Bound all shadow casters, including canopy, without rereading image data.
    pub fn peak(&self) -> i32 {
        self.peaks
            .iter()
            .copied()
            .max()
            .unwrap_or(HeightPatch::EMPTY)
    }

    /// Drop references extracted by the previous render frame.
    pub fn begin_frame(&mut self) {
        self.patches.clear();
    }

    /// Mirror a replacement or eviction into the CPU backing store before queuing it.
    /// Keeping both copies current allows Bevy to recreate the GPU image at any time.
    pub fn replace(
        &mut self,
        images: &mut Assets<Image>,
        key: IVec2,
        patch: Option<HeightPatch>,
    ) {
        let slot = key.rem_euclid(IVec2::splat(Self::TILES as i32)).as_uvec2();
        let origin = slot * HeightPatch::SIDE as u32;
        // Replace the bound and the pixels together, even for a wrapped alias.
        let index = slot.y as usize * Self::TILES + slot.x as usize;
        *self.peaks.get_mut(index).expect("wrapped height tile") =
            patch.as_ref().map_or(HeightPatch::EMPTY, |p| p.peak);
        let data = patch.map_or_else(|| Arc::clone(&self.empty), |p| p.pixels);
        if let Some(pixels) = images
            .get_mut_untracked(&self.image)
            .and_then(|img| img.data.as_mut())
        {
            for (z, row) in data
                .as_chunks::<{ HeightPatch::SIDE * CHANNELS }>()
                .0
                .iter()
                .enumerate()
            {
                let offset = ((origin.y as usize + z) * Self::SIZE
                    + origin.x as usize)
                    * CHANNELS;
                pixels
                    .get_mut(offset..offset + row.len())
                    .expect("wrapped height tile")
                    .copy_from_slice(row);
            }
        }
        self.patches.push((origin, data));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// West and east aliases share a slot. Removing the old tile must clear
    /// both its packed elevation and canopy before publishing a new occupant.
    #[test]
    fn wrapped_tile_removal_and_replacement_preserve_other_slots() {
        let mut images = Assets::default();
        let mut map = HeightMap::new(&mut images);
        assert_eq!(map.peak(), HeightPatch::EMPTY);
        let key = IVec2::splat(-1);
        let patch = [(-127, 0), (139, 37), (3552, 0)].into_iter().collect();
        map.replace(&mut images, key, Some(patch));
        assert_eq!(map.peak(), 3552);
        let (origin, bytes) = map.patches.first().unwrap();
        assert_eq!(
            *origin,
            UVec2::splat((HeightMap::SIZE - HeightPatch::SIDE) as u32)
        );
        assert_eq!(
            bytes.get(..12),
            Some([129, 0, 0, 255, 139, 1, 37, 255, 224, 14, 0, 255].as_slice())
        );
        map.begin_frame();
        map.replace(
            &mut images,
            IVec2::ZERO,
            Some([(17, 55)].into_iter().collect()),
        );
        map.replace(&mut images, key, None);
        // The next highest point includes its tree, even after the old peak leaves.
        assert_eq!(map.peak(), 72);
        assert!(map.patches.last().unwrap().1.iter().all(|v| *v == 0));
        map.replace(
            &mut images,
            key + IVec2::splat(HeightMap::TILES as i32),
            Some([(140, 8)].into_iter().collect()),
        );
        assert_eq!(map.peak(), 148);
        let pixels = images.get(&map.image).unwrap().data.as_ref().unwrap();
        let dst = (HeightMap::SIZE - HeightPatch::SIDE)
            * (HeightMap::SIZE + 1)
            * CHANNELS;
        assert_eq!(
            pixels.get(dst..dst + 8),
            Some([140, 1, 8, 255, 0, 0, 0, 0].as_slice())
        );
        assert_eq!(pixels.get(..4), Some([17, 1, 55, 255].as_slice()));
        // A replacement can lower the peak without an explicit intervening eviction.
        map.replace(
            &mut images,
            key,
            Some([(i32::MAX, 255), (-32, 3)].into_iter().collect()),
        );
        assert_eq!(map.peak(), 72);
        map.replace(&mut images, IVec2::ZERO, None);
        assert_eq!(map.peak(), -29);
    }
}
