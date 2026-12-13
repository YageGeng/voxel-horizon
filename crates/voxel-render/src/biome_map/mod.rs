//! Biome colors around the streaming anchor, sampled by terrain vertices.

use bevy::asset::RenderAssetUsages;
use bevy::image::{
    ImageAddressMode, ImageFilterMode, ImageSampler, ImageSamplerDescriptor,
};
use bevy::prelude::*;
use bevy::render::extract_resource::ExtractResource;
use bevy::render::render_resource::{
    Extent3d, TextureDimension, TextureFormat,
};
use std::sync::{Arc, Weak};
use voxel_chunk::{BiomeChanges, BiomeTile};
pub(crate) mod upload;

/// A wrapping texture of grass, foliage and water colors, one texel every
/// [`BiomeMap::SPACING`] blocks. Cell `c` lives at texel `c mod SIZE`, so moving the window
/// rewrites only the cells that enter it, and the repeating linear sampler blends across
/// the wrap seam. Texels not yet written are transparent, which shaders read as "keep the
/// block's fixed tint".
#[derive(Clone, Debug, ExtractResource, Resource)]
#[extract_app(bevy::render::RenderApp)]
pub struct BiomeMap {
    /// Grass, foliage and water layers, in [`voxel_block::BiomeTint`] code order.
    pub image: Handle<Image>,
}

impl BiomeMap {
    /// Texels per side. Must match `BIOME_SIZE` in `biome_grid.wesl`, which a test checks.
    pub const SIZE: u32 = 256;
    /// Blocks between neighboring texels. Must match `BIOME_SPACING` in `biome_grid.wesl`,
    /// which a test checks.
    pub const SPACING: i32 = BiomeTile::SPACING;
    /// Grass, foliage and water.
    const LAYERS: usize = 3;
    /// Bytes per texel.
    const TEXEL: usize = 4;

    /// A fully transparent map; the first [`BiomeWindow::follow`] fills it.
    pub(crate) fn new(images: &mut Assets<Image>) -> Self {
        let side = Self::SIZE;
        let mut image = Image::new(
            Extent3d {
                width: side,
                height: side,
                depth_or_array_layers: Self::LAYERS as u32,
            },
            TextureDimension::D2,
            vec![0; Self::LAYERS * (side * side) as usize * Self::TEXEL],
            TextureFormat::Rgba8UnormSrgb,
            // Kept in the main world too, so later windows only rewrite their new cells.
            RenderAssetUsages::default(),
        );
        image.sampler = ImageSampler::Descriptor(ImageSamplerDescriptor {
            address_mode_u: ImageAddressMode::Repeat,
            address_mode_v: ImageAddressMode::Repeat,
            mag_filter: ImageFilterMode::Linear,
            min_filter: ImageFilterMode::Linear,
            ..default()
        });
        Self {
            image: images.add(image),
        }
    }

    /// Each patch contains three tightly packed 8 by 8 RGBA layers.
    const PATCH_BYTES: usize = BiomeTile::SAMPLES * Self::TEXEL * Self::LAYERS;

    /// Keep the CPU copy current for device recreation, without marking the entire asset dirty.
    fn patch(
        pixels: &mut [u8],
        origin: UVec2,
        tile: Option<&BiomeTile>,
    ) -> [u8; Self::PATCH_BYTES] {
        let mut patch = [0; Self::PATCH_BYTES];
        let row_bytes = BiomeTile::SIDE * Self::TEXEL;
        let side = Self::SIZE as usize;
        let samples = tile.and_then(|t| t.colors.as_ref());
        for (line, row) in patch.chunks_exact_mut(row_bytes).enumerate() {
            let layer = line / BiomeTile::SIDE;
            let z = line % BiomeTile::SIDE;
            if let Some(grid) = samples {
                for (x, pixel) in row
                    .as_chunks_mut::<{ Self::TEXEL }>()
                    .0
                    .iter_mut()
                    .enumerate()
                {
                    if let Some([r, g, b]) = grid
                        .get(z * BiomeTile::SIDE + x)
                        .and_then(|colors| colors.get(layer))
                    {
                        pixel.copy_from_slice(&[*r, *g, *b, 255]);
                    }
                }
            }
            let offset = ((layer * side + origin.y as usize + z) * side
                + origin.x as usize)
                * Self::TEXEL;
            if let Some(dst) = pixels.get_mut(offset..offset + row_bytes) {
                dst.copy_from_slice(row);
            }
        }
        patch
    }
}

/// CPU-only state stays outside the material handle cloned into the render world.
#[derive(Default, Resource)]
pub struct BiomeWindow {
    stamp: Option<(IVec2, u64, AssetId<Image>)>,
    slots: Vec<Option<Weak<BiomeTile>>>,
    patches: Vec<(UVec2, Arc<[u8; BiomeMap::PATCH_BYTES]>)>,
}

impl BiomeWindow {
    const WIDTH: usize = BiomeMap::SIZE as usize / BiomeTile::SIDE;

    /// Combine entering strips and live changes into one mask per row, deduplicating events.
    fn dirty(
        &self,
        first: IVec2,
        changes: &BiomeChanges,
        image: AssetId<Image>,
    ) -> [u32; Self::WIDTH] {
        const _: () = assert!(BiomeWindow::WIDTH == u32::BITS as usize);
        let full = [u32::MAX; Self::WIDTH];
        let Some((old, cursor, handle)) = self.stamp else {
            return full;
        };
        let size = Self::WIDTH as i32;
        let shift = old - first;
        if image != handle || shift.abs().max_element() >= size {
            return full;
        }
        let Some(keys) = changes.since(cursor) else {
            return full;
        };
        // Coordinates are local to the new window until the final wrapped texture write.
        let strip = if shift.x > 0 {
            u32::MAX >> (size - shift.x)
        } else if shift.x < 0 {
            u32::MAX << (size + shift.x)
        } else {
            0
        };
        let mut rows = [strip; Self::WIDTH];
        if shift.y != 0 {
            for (z, row) in rows.iter_mut().enumerate() {
                if !(0..size).contains(&(z as i32 - shift.y)) {
                    *row = u32::MAX;
                }
            }
        }
        for key in keys {
            let local = key - first;
            if (0..size).contains(&local.x)
                && let Some(row) =
                    rows.get_mut(local.y.cast_unsigned() as usize)
            {
                *row |= 1 << local.x;
            }
        }
        rows
    }

    /// Visit only the dirty columns and forward changed patches to the GPU upload queue.
    pub fn follow<'a>(
        &mut self,
        center: IVec2,
        changes: &BiomeChanges,
        map: &BiomeMap,
        images: &mut Assets<Image>,
        lookup: impl Fn(IVec2) -> Option<&'a Arc<BiomeTile>>,
    ) -> usize {
        self.patches.clear();
        let size = IVec2::splat(Self::WIDTH as i32);
        let first = center - size / 2;
        let stamp = (first, changes.revision(), map.image.id());
        if self.stamp == Some(stamp) {
            return 0;
        }
        let Some(pixels) = images
            .get_mut_untracked(&map.image)
            .and_then(|img| img.data.as_mut())
        else {
            return 0;
        };
        if self.stamp.is_some_and(|(_, _, id)| id != map.image.id()) {
            self.slots.clear();
        }
        self.slots.resize_with(Self::WIDTH * Self::WIDTH, || None);
        for (z, mut row) in self
            .dirty(first, changes, map.image.id())
            .into_iter()
            .enumerate()
        {
            while row != 0 {
                let key =
                    first + IVec2::new(row.trailing_zeros() as i32, z as i32);
                row &= row - 1;
                let offset = key.rem_euclid(size).as_uvec2();
                let index = offset.y as usize * Self::WIDTH + offset.x as usize;
                let Some(slot) = self.slots.get_mut(index) else {
                    continue;
                };
                let next = lookup(key).filter(|tile| tile.colors.is_some());
                if match (slot.as_ref(), next) {
                    (Some(prev), Some(tile)) => {
                        std::ptr::eq(prev.as_ptr(), Arc::as_ptr(tile))
                    },
                    (None, None) => true,
                    _ => false,
                } {
                    continue;
                }
                let origin = offset * BiomeTile::SIDE as u32;
                let data =
                    BiomeMap::patch(pixels, origin, next.map(AsRef::as_ref));
                self.patches.push((origin, Arc::new(data)));
                *slot = next.map(Arc::downgrade);
            }
        }
        self.stamp = Some(stamp);
        self.patches.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use voxel_chunk::Biome;

    /// An unmoving camera must see late tiles, negative coordinates, eviction and wraparound.
    #[test]
    fn tiles_follow_arrivals_and_clear_after_unload() {
        let mut images = Assets::<Image>::default();
        let map = BiomeMap::new(&mut images);
        let mut window = BiomeWindow::default();
        let key = IVec2::new(-1, -1);
        let mut changes = BiomeChanges::default();
        let tile = Arc::new(BiomeTile {
            cells: [Biome::Taiga; BiomeTile::CELLS],
            colors: Some(
                [[[11, 28, 19], [42, 64, 89], [90, 170, 204]];
                    BiomeTile::SAMPLES],
            ),
        });
        assert_eq!(
            window.follow(key, &changes, &map, &mut images, |_| None),
            0
        );
        changes.record(key);
        assert_eq!(
            window.follow(key, &changes, &map, &mut images, |k| (k == key)
                .then_some(&tile)),
            1
        );
        let pixels = images.get(&map.image).unwrap().data.as_ref().unwrap();
        assert_eq!(pixels.last_chunk::<4>().unwrap(), &[90, 170, 204, 255]);
        assert_eq!(
            window.follow(key, &changes, &map, &mut images, |_| panic!(
                "idle lookup"
            )),
            0
        );
        assert_eq!(
            window.follow(key + IVec2::X, &changes, &map, &mut images, |k| (k
                == key)
                .then_some(&tile)),
            0
        );
        changes.record(key);
        assert_eq!(
            window.follow(key, &changes, &map, &mut images, |_| None),
            1
        );
        assert!(
            images
                .get(&map.image)
                .unwrap()
                .data
                .as_ref()
                .unwrap()
                .iter()
                .all(|&b| b == 0)
        );
        changes.record(key);
        assert_eq!(
            window.follow(key, &changes, &map, &mut images, |k| (k == key)
                .then_some(&tile)),
            1
        );
        assert_eq!(
            window.follow(
                key + IVec2::splat(32),
                &changes,
                &map,
                &mut images,
                |k| (k == key).then_some(&tile)
            ),
            1
        );
    }

    /// Duplicate events update one tile, camera movement checks only new strips, and missed
    /// history forces a full reconciliation even if the camera never moved.
    #[test]
    fn dirty_tiles_bound_lookups_and_upload_bytes() {
        use std::cell::Cell;
        let mut images = Assets::<Image>::default();
        let map = BiomeMap::new(&mut images);
        let mut window = BiomeWindow::default();
        let mut changes = BiomeChanges::default();
        let key = IVec2::new(-4, 1);
        let tile = Arc::new(BiomeTile {
            cells: [Biome::Plains; BiomeTile::CELLS],
            colors: Some(
                [[[21, 32, 85], [40, 110, 65], [80, 150, 211]];
                    BiomeTile::SAMPLES],
            ),
        });
        let n = Cell::new(0);
        let lookup = |at| {
            n.set(n.get() + 1);
            (at == key).then_some(&tile)
        };
        window.follow(key, &changes, &map, &mut images, |_| None);
        changes.record(key);
        changes.record(key);
        assert_eq!(window.follow(key, &changes, &map, &mut images, lookup), 1);
        assert_eq!(n.replace(0), 1);
        let [(origin, data)] = window.patches.as_slice() else {
            panic!("one column patch")
        };
        assert_eq!(*origin, UVec2::new(224, 8));
        assert_eq!(data.len(), 768);
        for (layer, rgb) in
            [[21, 32, 85, 255], [40, 110, 65, 255], [80, 150, 211, 255]]
                .iter()
                .enumerate()
        {
            assert_eq!(
                data.get(layer * 256..layer * 256 + 4),
                Some(rgb.as_slice())
            );
        }
        assert_eq!(
            window.follow(
                key + IVec2::ONE,
                &changes,
                &map,
                &mut images,
                lookup
            ),
            0
        );
        assert_eq!(n.replace(0), 63);
        assert!(window.patches.is_empty());
        for _ in 0..1025 {
            changes.record(key);
        }
        assert_eq!(
            window.follow(
                key + IVec2::ONE,
                &changes,
                &map,
                &mut images,
                lookup
            ),
            0
        );
        assert_eq!(n.get(), 1024);
    }

    /// Shaders address the map on the same grid as [`BiomeWindow::follow`] writes.
    #[test]
    fn shader_samples_the_map_grid() {
        let shader = include_str!("../biome_grid.wesl");
        for (name, value) in [
            ("BIOME_SPACING", BiomeMap::SPACING as f32),
            ("BIOME_SIZE", BiomeMap::SIZE as f32),
        ] {
            let line = format!("const {name}: f32 = {value:.1};");
            assert!(shader.contains(&line), "biome_grid.wesl lacks `{line}`");
        }
    }
}
