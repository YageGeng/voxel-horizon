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
    /// Center cell of the window last written; `None` before the first write.
    center: Option<IVec2>,
}

impl BiomeMap {
    /// Texels per side. Must match `BIOME_SIZE` in `voxel_biome.wesl`, which a test checks.
    pub const SIZE: u32 = 256;
    /// Blocks between neighboring texels. Must match `BIOME_SPACING` in `voxel_biome.wesl`,
    /// which a test checks.
    pub const SPACING: i32 = 4;
    /// Grass, foliage and water.
    const LAYERS: usize = 3;
    /// Bytes per texel.
    const TEXEL: usize = 4;

    /// A fully transparent map; the first [`Self::follow`] fills it.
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
            center: None,
        }
    }

    /// Writes the cells entering the window of [`Self::SIZE`] cells per side around block
    /// column `center`, with `colors` giving the grass, foliage and water sRGB colors at a
    /// block column. Returns how many cells were written; an unchanged window writes none
    /// and leaves the image untouched, so it is not uploaded again.
    pub fn follow(
        &mut self,
        center: IVec2,
        images: &mut Assets<Image>,
        colors: impl Fn(IVec2) -> [[u8; 3]; 3],
    ) -> usize {
        let center = center.div_euclid(IVec2::splat(Self::SPACING));
        let previous = self.center.replace(center);
        if previous == Some(center) {
            return 0;
        }
        let Some(mut image) = images.get_mut(&self.image) else {
            tracing::warn!(
                "biome map image is missing; terrain keeps fixed tints"
            );
            return 0;
        };
        let Some(data) = image.data.as_mut() else {
            tracing::warn!(
                "biome map has no main-world pixels; terrain keeps fixed tints"
            );
            return 0;
        };
        let size = IVec2::splat(Self::SIZE as i32);
        let half = size / 2;
        // Cells already written for the previous window keep their colors.
        let kept = |cell: IVec2| {
            previous.is_some_and(|old| {
                let offset = cell - old + half;
                offset.cmpge(IVec2::ZERO).all() && offset.cmplt(size).all()
            })
        };
        let layer = (Self::SIZE * Self::SIZE) as usize * Self::TEXEL;
        let mut written = 0;
        for z in center.y - half.y..center.y + half.y {
            for x in center.x - half.x..center.x + half.x {
                let cell = IVec2::new(x, z);
                if kept(cell) {
                    continue;
                }
                let texel = cell.rem_euclid(size).as_uvec2();
                let at =
                    (texel.y * Self::SIZE + texel.x) as usize * Self::TEXEL;
                for (i, [r, g, b]) in
                    colors(cell * Self::SPACING).into_iter().enumerate()
                {
                    let start = i * layer + at;
                    if let Some(bytes) =
                        data.get_mut(start..start + Self::TEXEL)
                    {
                        bytes.copy_from_slice(&[r, g, b, u8::MAX]);
                    }
                }
                written += 1;
            }
        }
        tracing::debug!(
            "biome map moved to cell {}: wrote {} cells",
            center,
            written
        );
        written
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The first window writes every cell at its wrapped texel; moving by one chunk writes
    /// only the entering strip and keeps the rest.
    #[test]
    fn follow_writes_entering_cells_at_wrapped_texels() {
        let mut images = Assets::<Image>::default();
        let mut map = BiomeMap::new(&mut images);
        // The low bytes of the block column, which the colors encode.
        let low = |p: IVec2| p.to_array().map(|v| v.to_le_bytes()[0]);
        let colors = |p: IVec2| {
            let [x, z] = low(p);
            [[x, z, 1], [2; 3], [3; 3]]
        };
        let size = BiomeMap::SIZE as usize;
        assert_eq!(
            map.follow(IVec2::new(-1, 1), &mut images, colors),
            size * size
        );
        assert_eq!(map.follow(IVec2::new(-3, 2), &mut images, colors), 0);
        // One chunk east: four new columns of cells.
        assert_eq!(
            map.follow(IVec2::new(15, 1), &mut images, colors),
            4 * size
        );
        let data = images.get(&map.image).unwrap().data.as_ref().unwrap();
        let texel = |layer: usize, cell: IVec2| {
            let t = cell.rem_euclid(IVec2::splat(size as i32)).as_uvec2();
            let at = ((layer * size + t.y as usize) * size + t.x as usize) * 4;
            data.get(at..at + 4).expect("texel inside the map")
        };
        // Block column (-400, 4) is cell (-100, 1), inside both windows.
        assert_eq!(texel(0, IVec2::new(-100, 1)), [112, 4, 1, 255]);
        assert_eq!(texel(2, IVec2::new(-100, 1)), [3, 3, 3, 255]);
        // The east edge of the new window replaced the west edge of the old one.
        let east = IVec2::new(130, -7);
        let [x, z] = low(east * BiomeMap::SPACING);
        assert_eq!(texel(0, east), [x, z, 1, 255]);
    }

    /// Shaders address the map on the same grid as [`BiomeMap::follow`] writes.
    #[test]
    fn shader_samples_the_map_grid() {
        let shader = include_str!("../../../assets/shaders/voxel_biome.wesl");
        for (name, value) in [
            ("BIOME_SPACING", BiomeMap::SPACING as f32),
            ("BIOME_SIZE", BiomeMap::SIZE as f32),
        ] {
            let line = format!("const {name}: f32 = {value:.1};");
            assert!(shader.contains(&line), "voxel_biome.wesl lacks `{line}`");
        }
    }
}
