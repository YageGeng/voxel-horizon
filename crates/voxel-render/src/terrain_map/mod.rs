//! Rolling biome and elevation maps shared by the near and distant terrain.

use bevy::asset::RenderAssetUsages;
use bevy::prelude::*;
use bevy::render::extract_resource::ExtractResource;
use bevy::render::render_resource::{
    Extent3d, TextureDimension, TextureFormat,
};
use std::sync::{Arc, Weak};
use voxel_chunk::{Biome, BiomeChanges, BiomeTile};
mod height;
pub(crate) mod upload;
pub use height::{HeightMap, HeightPatch};

/// The ID texture wraps around the anchor. Index zero and transparent palette
/// entries use the material's fixed tint; valid biome IDs are stored one-based.
#[derive(Clone, Debug, ExtractResource, Resource)]
#[extract_app(bevy::render::RenderApp)]
pub struct BiomeMap {
    /// One R8 texel per block column, with no interpolated coordinates or RGB data.
    pub image: Handle<Image>,
    /// One sRGB row per biome, plus the transparent fallback row.
    pub palette: Handle<Image>,
}

impl BiomeMap {
    /// Thirty-two chunks per side, addressed modulo the texture dimensions in WESL.
    pub const SIZE: u32 = BiomeTile::SIDE as u32 * 32;
    const PATCH_BYTES: usize = BiomeTile::CELLS;
    const SWATCHES: usize = 3;

    /// Allocate the rolling ID window separately so changing terrain never copies the palette.
    pub(crate) fn new(images: &mut Assets<Image>) -> Self {
        let image = Image::new_fill(
            Extent3d {
                width: Self::SIZE,
                height: Self::SIZE,
                depth_or_array_layers: 1,
            },
            TextureDimension::D2,
            &[0],
            TextureFormat::R8Unorm,
            RenderAssetUsages::default(),
        );
        let palette = Image::new_fill(
            Extent3d {
                width: Self::SWATCHES as u32,
                height: Biome::ALL.len() as u32 + 1,
                depth_or_array_layers: 1,
            },
            TextureDimension::D2,
            &[0; 4],
            TextureFormat::Rgba8UnormSrgb,
            RenderAssetUsages::default(),
        );
        Self {
            image: images.add(image),
            palette: images.add(palette),
        }
    }

    /// Update only when a world or pack changes. Zero alpha keeps the authored
    /// material tint when a world has no biome palette.
    pub fn set_palette(
        &self,
        images: &mut Assets<Image>,
        colors: impl Fn(Biome) -> Option<[[u8; 3]; Self::SWATCHES]>,
    ) {
        if let Some(mut image) = images.get_mut(&self.palette)
            && let Some(bytes) = image.data.as_mut()
        {
            let pixels = bytes.as_chunks_mut::<4>().0;
            for (row, biome) in pixels
                .as_chunks_mut::<{ Self::SWATCHES }>()
                .0
                .iter_mut()
                .skip(1)
                .zip(Biome::ALL)
            {
                *row = colors(biome)
                    .map_or([[0; 4]; Self::SWATCHES], |swatches| {
                        swatches.map(|[r, g, b]| [r, g, b, 255])
                    });
            }
        }
    }

    /// Keep the CPU copy current for GPU recreation and upload only changed columns.
    fn patch(
        pixels: &mut [u8],
        origin: UVec2,
        tile: Option<&BiomeTile>,
    ) -> [u8; Self::PATCH_BYTES] {
        let patch = tile
            .map_or([0; Self::PATCH_BYTES], |t| t.cells.map(|id| id as u8 + 1));
        for (z, row) in patch
            .as_chunks::<{ BiomeTile::SIDE }>()
            .0
            .iter()
            .enumerate()
        {
            let offset = (origin.y as usize + z) * Self::SIZE as usize
                + origin.x as usize;
            if let Some(dst) = pixels.get_mut(offset..offset + BiomeTile::SIDE)
            {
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
                let next = lookup(key);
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
        assert_eq!(pixels.last(), Some(&(Biome::Taiga as u8 + 1)));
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
        // IDs occupy a single byte for each column, including negative world positions.
        assert_eq!(*origin, UVec2::new(896, 32));
        assert_eq!(data.len(), BiomeTile::CELLS);
        assert!(data.iter().all(|&id| id == Biome::Plains as u8 + 1));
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

    /// Updating a palette replaces its rows without changing the classification map.
    #[test]
    fn all_biomes_share_a_single_palette_with_fixed_material_fallback() {
        let mut images = Assets::<Image>::default();
        let map = BiomeMap::new(&mut images);
        map.set_palette(&mut images, |kind| Some([[kind as u8, 91, 50]; 3]));
        let bytes = images.get(&map.palette).unwrap().data.as_ref().unwrap();
        assert_eq!(bytes.len(), (Biome::ALL.len() + 1) * 12);
        assert_eq!(&bytes[..12], &[0; 12]);
        for kind in Biome::ALL {
            let row = (kind as usize + 1) * 12;
            assert_eq!(
                &bytes[row..row + 12],
                [[kind as u8, 91, 50, 255]; 3].as_flattened()
            );
        }
        map.set_palette(&mut images, |_| None);
        assert!(
            images
                .get(&map.palette)
                .unwrap()
                .data
                .as_ref()
                .unwrap()
                .iter()
                .all(|&b| b == 0)
        );
    }
}
