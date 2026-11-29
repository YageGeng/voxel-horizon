//! Packs block textures and animation frames into one 2D array image.

use std::collections::HashMap;

use bevy::asset::RenderAssetUsages;
use bevy::image::{
    Image, ImageAddressMode, ImageFilterMode, ImageSampler,
    ImageSamplerDescriptor,
};
use bevy::math::UVec2;
use bevy::render::render_resource::{
    Extent3d, TextureDimension, TextureFormat,
};
use voxel_block::{AnimFile, TextureRef, TextureTable};

use crate::ContentError;

/// Collects square texture layers of one size.
#[derive(Debug, Default)]
pub struct TextureArrayBuilder {
    /// Edge length shared by every layer, set by the first texture.
    size: Option<u32>,
    /// RGBA8 pixels of each layer with its `[frames, frame_ms]`.
    layers: Vec<(Vec<u8>, [u32; 2])>,
    /// Name to array location.
    table: HashMap<String, TextureRef>,
}

impl TextureArrayBuilder {
    /// Bytes per RGBA8 texel.
    const TEXEL: usize = 4;

    /// Adds a texture; animated textures are vertical strips of square
    /// frames, each becoming its own layer.
    ///
    /// # Errors
    /// Size mismatches, partial animation frames or unsupported formats.
    pub fn push(
        &mut self,
        name: &str,
        image: &Image,
        anim: Option<&AnimFile>,
    ) -> Result<(), ContentError> {
        let actual = image.size();
        let size = *self.size.get_or_insert(actual.x);
        let expected = UVec2::new(size, size);
        let frames = match anim {
            None if actual == expected => 1,
            Some(_) if actual.x == size && actual.y.is_multiple_of(size) => {
                actual.y / size
            }
            Some(_) if actual.x == size => {
                return Err(ContentError::BadAnimStrip {
                    texture: name.to_owned(),
                });
            }
            _ => {
                return Err(ContentError::TextureSize {
                    texture: name.to_owned(),
                    expected,
                    actual,
                });
            }
        };
        let bad_strip = || ContentError::BadAnimStrip {
            texture: name.to_owned(),
        };
        let frame_count = u8::try_from(frames).map_err(|_e| bad_strip())?;
        let rgba =
            image.rgba8().ok_or_else(|| ContentError::TextureFormat {
                texture: name.to_owned(),
            })?;
        let base_layer =
            u16::try_from(self.layers.len()).map_err(|_e| bad_strip())?;
        // Negative or NaN frame times fall back to the slowest speed.
        let frame_ms = anim.map_or(0, |a| {
            std::time::Duration::try_from_secs_f32(a.frame_time)
                .ok()
                .and_then(|d| u16::try_from(d.as_millis()).ok())
                .unwrap_or(u16::MAX)
                .max(1)
        });
        let frame_bytes = (size * size) as usize * TextureArrayBuilder::TEXEL;
        // Every frame layer carries its animation's parameters; still
        // textures are one frame lasting 1 ms (never advances).
        let animation = [u32::from(frame_count), u32::from(frame_ms).max(1)];
        self.layers.extend(
            rgba.chunks_exact(frame_bytes)
                .map(|frame| (frame.to_vec(), animation)),
        );
        self.table
            .insert(name.to_owned(), TextureRef { base_layer });
        Ok(())
    }

    /// Halves a square RGBA8 level of edge `edge` with a 2×2 box filter.
    ///
    /// ponytail: averages in sRGB space and does not preserve alpha
    /// coverage, so distant leaves thin out; use linear-space,
    /// coverage-preserving mips if that becomes visible.
    fn downsample(level: &[u8], edge: u32) -> Vec<u8> {
        let half = (edge / 2).max(1) as usize;
        let edge = edge as usize;
        let mut out =
            Vec::with_capacity(half * half * TextureArrayBuilder::TEXEL);
        for y in 0..half {
            for x in 0..half {
                for c in 0..TextureArrayBuilder::TEXEL {
                    let at = |dx: usize, dy: usize| {
                        let i = ((y * 2 + dy) * edge + (x * 2 + dx))
                            * TextureArrayBuilder::TEXEL
                            + c;
                        u32::from(level.get(i).copied().unwrap_or(0))
                    };
                    let sum = at(0, 0) + at(1, 0) + at(0, 1) + at(1, 1);
                    out.push(u8::try_from(sum / 4).unwrap_or(u8::MAX));
                }
            }
        }
        out
    }

    /// Builds the array image (with a full mip chain), the name table and
    /// the per-layer animation table.
    #[must_use]
    pub fn finish(self) -> TextureArray {
        let size = self.size.unwrap_or(1).max(1);
        let layer_count = u32::try_from(self.layers.len()).unwrap_or(0).max(1);
        let mip_levels = size.ilog2() + 1;
        // wgpu's default layer-major order: every mip of layer 0, then
        // every mip of layer 1, and so on.
        let mut data = Vec::new();
        let blank =
            vec![0u8; (size * size) as usize * TextureArrayBuilder::TEXEL];
        let layers = if self.layers.is_empty() {
            vec![(blank, [1, 1])]
        } else {
            self.layers
        };
        let animations = layers.iter().map(|(_, anim)| *anim).collect();
        for (layer, _) in &layers {
            let mut level = layer.clone();
            let mut edge = size;
            data.extend_from_slice(&level);
            while edge > 1 {
                level = Self::downsample(&level, edge);
                edge /= 2;
                data.extend_from_slice(&level);
            }
        }
        let mut image = Image::new_uninit(
            Extent3d {
                width: size,
                height: size,
                depth_or_array_layers: layer_count,
            },
            TextureDimension::D2,
            TextureFormat::Rgba8UnormSrgb,
            RenderAssetUsages::RENDER_WORLD,
        );
        image.data = Some(data);
        image.texture_descriptor.mip_level_count = mip_levels;
        // Merged quads carry UVs past 1, tiling each layer across them.
        image.sampler = ImageSampler::Descriptor(ImageSamplerDescriptor {
            address_mode_u: ImageAddressMode::Repeat,
            address_mode_v: ImageAddressMode::Repeat,
            mag_filter: ImageFilterMode::Nearest,
            min_filter: ImageFilterMode::Linear,
            mipmap_filter: ImageFilterMode::Linear,
            ..ImageSamplerDescriptor::default()
        });
        TextureArray {
            image,
            table: TextureTable(self.table),
            animations,
        }
    }
}

/// The assembled block texture array.
#[derive(Debug)]
pub struct TextureArray {
    /// All layers with full mip chains.
    pub image: Image,
    /// Texture name to array location.
    pub table: TextureTable,
    /// `[frames, frame_ms]` per layer, indexed by layer.
    pub animations: Vec<[u32; 2]>,
}

/// RGBA8 access to images of any loadable format.
trait Rgba8 {
    /// RGBA8 pixels, converting other formats; `None` if unsupported.
    fn rgba8(&self) -> Option<Vec<u8>>;
}

impl Rgba8 for Image {
    fn rgba8(&self) -> Option<Vec<u8>> {
        let format = self.texture_descriptor.format;
        if format == TextureFormat::Rgba8UnormSrgb
            || format == TextureFormat::Rgba8Unorm
        {
            return self.data.clone();
        }
        self.convert(TextureFormat::Rgba8UnormSrgb)?.data
    }
}

#[cfg(test)]
mod tests {
    use bevy::asset::RenderAssetUsages;
    use bevy::image::Image;
    use bevy::render::render_resource::{
        Extent3d, TextureDimension, TextureFormat,
    };
    use voxel_block::{AnimFile, TextureRef};

    use super::*;
    use crate::ContentError;

    fn image(w: u32, h: u32, value: u8) -> Image {
        Image::new_fill(
            Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
            TextureDimension::D2,
            &[value, value, value, 255],
            TextureFormat::Rgba8UnormSrgb,
            RenderAssetUsages::all(),
        )
    }

    #[test]
    fn rejects_mismatched_texture_size() {
        let mut b = TextureArrayBuilder::default();
        b.push("a", &image(128, 128, 1), None).unwrap();
        let err = b.push("b", &image(64, 64, 1), None).unwrap_err();
        assert!(
            matches!(err, ContentError::TextureSize { ref texture, .. } if texture == "b")
        );
        assert!(err.to_string().contains("`b`"));
    }

    #[test]
    fn anim_strip_occupies_consecutive_layers() {
        let mut b = TextureArrayBuilder::default();
        b.push("a", &image(128, 128, 1), None).unwrap();
        b.push(
            "water",
            &image(128, 1024, 2),
            Some(&AnimFile { frame_time: 0.15 }),
        )
        .unwrap();
        let built = b.finish();
        let (array, table) = (built.image, built.table);
        assert_eq!(table.get("water"), Some(TextureRef { base_layer: 1 }));
        assert_eq!(array.texture_descriptor.size.depth_or_array_layers, 9);
        assert_eq!(array.texture_descriptor.mip_level_count, 8);
    }

    #[test]
    fn animation_table_covers_every_layer() {
        let mut b = TextureArrayBuilder::default();
        b.push("a", &image(128, 128, 1), None).unwrap();
        b.push(
            "water",
            &image(128, 1024, 2),
            Some(&AnimFile { frame_time: 0.15 }),
        )
        .unwrap();
        let built = b.finish();
        assert_eq!(built.animations.len(), 9);
        assert_eq!(built.animations[0], [1, 1]);
        assert!(built.animations[1..].iter().all(|a| *a == [8, 150]));
    }

    #[test]
    fn rejects_strip_with_partial_frame() {
        let mut b = TextureArrayBuilder::default();
        let err = b
            .push(
                "w",
                &image(128, 200, 1),
                Some(&AnimFile { frame_time: 0.1 }),
            )
            .unwrap_err();
        assert!(matches!(err, ContentError::BadAnimStrip { .. }));
    }

    #[test]
    fn still_texture_must_be_square() {
        let mut b = TextureArrayBuilder::default();
        let err = b.push("tall", &image(128, 256, 1), None).unwrap_err();
        assert!(matches!(err, ContentError::TextureSize { .. }));
    }

    /// Tiled quads need repeat addressing within each layer.
    #[test]
    fn sampler_repeats_for_tiled_quads() {
        let mut b = TextureArrayBuilder::default();
        b.push("a", &image(4, 4, 1), None).unwrap();
        let ImageSampler::Descriptor(d) = b.finish().image.sampler else {
            panic!("expected an explicit sampler");
        };
        assert_eq!(
            (d.address_mode_u, d.address_mode_v),
            (ImageAddressMode::Repeat, ImageAddressMode::Repeat)
        );
    }

    #[test]
    fn mip_chain_averages_texels() {
        let mut b = TextureArrayBuilder::default();
        b.push("grey", &image(4, 4, 100), None).unwrap();
        let data = b.finish().image.data.unwrap();
        // 4x4 + 2x2 + 1x1 texels of RGBA8.
        assert_eq!(data.len(), (16 + 4 + 1) * 4);
        assert_eq!(&data[data.len() - 4..], &[100, 100, 100, 255]);
    }
}
