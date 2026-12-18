//! Packs block textures and animation frames in logical order before device-specific paging.

use std::collections::HashMap;

use bevy::asset::RenderAssetUsages;
use bevy::color::{ColorToComponents, ColorToPacked, LinearRgba, Srgba};
use bevy::image::{
    Image, ImageAddressMode, ImageFilterMode, ImageSampler,
    ImageSamplerDescriptor,
};
use bevy::math::UVec2;
use bevy::render::render_resource::{
    Extent3d, TextureDimension, TextureFormat,
};
use voxel_block::{
    AnimationMeta, CompositeTextureFile, McMeta, ResourceLocation, TextureRef,
    TextureTable,
};

mod mips;
mod pages;

use self::mips::TextureLayer;
pub use self::pages::TexturePages;
use crate::ContentError;

/// Collects square texture layers of one size.
#[derive(Debug, Default)]
pub struct TextureArrayBuilder {
    /// Edge length shared by every layer, set by the first texture.
    size: Option<u32>,
    /// One independently filtered image per animation frame.
    layers: Vec<TextureLayer>,
    /// Texture id to array location.
    table: HashMap<ResourceLocation, TextureRef>,
}

impl TextureArrayBuilder {
    /// Bytes per RGBA8 texel.
    const TEXEL: usize = 4;

    /// Adds texture `id` with the animation, opacity and mip policy of its optional
    /// `.mcmeta`; an animated texture is a vertical strip of square frames, each becoming its
    /// own layer. The authored opacity applies before the strip is split.
    ///
    /// # Errors
    /// Size mismatches, edges that are not a power of two, partial animation frames or
    /// unsupported formats.
    pub fn push(
        &mut self,
        id: &ResourceLocation,
        image: &Image,
        meta: Option<&McMeta>,
    ) -> Result<(), ContentError> {
        let frame_ms = meta
            .and_then(|m| m.animation.as_ref())
            .map(AnimationMeta::frame_ms);
        let opacity = meta.and_then(|m| m.opacity).unwrap_or(u8::MAX);
        let preserve_coverage = meta.is_some_and(|m| m.preserve_alpha_coverage);
        let emission = meta
            .and_then(|m| m.emission)
            .map_or([0.0; 2], |e| [e.strength, e.threshold]);
        // Names are built only on the error paths.
        let name = || id.to_string();
        let actual = image.size();
        let size = *self.size.get_or_insert(actual.x);
        // Mips halve the edge down to one texel, so it must be a power of two.
        if !size.is_power_of_two() {
            return Err(ContentError::TextureSize {
                texture: name(),
                expected: UVec2::splat(size.next_power_of_two()),
                actual,
            });
        }
        let expected = UVec2::splat(size);
        let frames = match frame_ms {
            None if actual == expected => 1,
            Some(_) if actual.x == size && actual.y.is_multiple_of(size) => {
                actual.y / size
            },
            Some(_) if actual.x == size => {
                return Err(ContentError::BadAnimStrip { texture: name() });
            },
            _ => {
                return Err(ContentError::TextureSize {
                    texture: name(),
                    expected,
                    actual,
                });
            },
        };
        let bad_strip = || ContentError::BadAnimStrip { texture: name() };
        let frame_count = u8::try_from(frames).map_err(|_e| bad_strip())?;
        let mut rgba = image
            .rgba8()
            .ok_or_else(|| ContentError::TextureFormat { texture: name() })?;
        if opacity != u8::MAX {
            for alpha in rgba.iter_mut().skip(3).step_by(Self::TEXEL) {
                *alpha = ((u16::from(*alpha) * u16::from(opacity) + 127) / 255)
                    as u8;
            }
        }
        let base_layer =
            u16::try_from(self.layers.len()).map_err(|_e| bad_strip())?;
        // Frame times beyond u16 milliseconds play at the slowest speed.
        let frame_ms = frame_ms
            .map_or(0, |ms| u16::try_from(ms).unwrap_or(u16::MAX).max(1));
        let frame_bytes = (size * size) as usize * TextureArrayBuilder::TEXEL;
        // Every frame layer carries its animation's parameters; still
        // textures are one frame lasting 1 ms (never advances).
        let animation = [u32::from(frame_count), u32::from(frame_ms).max(1)];
        // Every frame of an emissive texture glows alike.
        let layer = |pixels| {
            TextureLayer::builder()
                .pixels(pixels)
                .animation(animation)
                .preserve_coverage(preserve_coverage)
                .emission(emission)
                .build()
        };
        if frames == 1 {
            // A still texture is one layer: keep its pixels without a copy.
            self.layers.push(layer(rgba));
        } else {
            self.layers.extend(
                rgba.chunks_exact(frame_bytes)
                    .map(|frame| layer(frame.to_vec())),
            );
        }
        self.table.insert(id.clone(), TextureRef { base_layer });
        Ok(())
    }

    /// Draws `file`'s layers in order onto a transparent square of the array's edge
    /// and adds the result as a still texture, leaving every source file untouched.
    ///
    /// # Errors
    /// A missing or unconvertible source, a region outside its source or the
    /// canvas, a PNG texture of the same name, or no earlier texture to fix the array's edge.
    pub(crate) fn push_composite<'a>(
        &mut self,
        id: &ResourceLocation,
        file: &CompositeTextureFile,
        source: impl Fn(&ResourceLocation) -> Option<&'a Image>,
    ) -> Result<(), ContentError> {
        let fail = |reason: String| {
            let error = ContentError::Composite {
                texture: id.to_string(),
                reason,
            };
            tracing::error!("{}", error);
            error
        };
        if self.table.contains_key(id) {
            return Err(fail("a PNG texture already has this name".to_owned()));
        }
        let size = self.size.ok_or_else(|| {
            fail("no block texture precedes it to fix the size".to_owned())
        })?;
        let fits = |start: u32, len: u32, limit: u32| {
            start.checked_add(len).is_some_and(|end| end <= limit)
        };
        let mut canvas =
            vec![0_u8; (size * size) as usize * TextureArrayBuilder::TEXEL];
        for layer in &file.layers {
            let name = &layer.texture;
            let image = source(name)
                .ok_or_else(|| fail(format!("unknown source `{name}`")))?;
            let pixels = image.rgba8().ok_or_else(|| {
                fail(format!("source `{name}` has an unsupported pixel format"))
            })?;
            let UVec2 {
                x: width,
                y: height,
            } = image.size();
            let [x, y, w, h] = layer.region.unwrap_or([0, 0, width, height]);
            let [dx, dy] = layer.at;
            if !(fits(x, w, width)
                && fits(y, h, height)
                && fits(dx, w, size)
                && fits(dy, h, size))
            {
                return Err(fail(format!(
                    "region {:?} of `{name}` ({width}x{height}) at {:?} leaves the {size}x{size} canvas or its source",
                    [x, y, w, h],
                    layer.at
                )));
            }
            let [tr, tg, tb] = layer.tint.unwrap_or([u8::MAX; 3]);
            let scale = |c: u8, by: u8| {
                ((u16::from(c) * u16::from(by) + 127) / 255) as u8
            };
            for row in 0..h {
                let from_row = if layer.flip_y {
                    y + h - 1 - row
                } else {
                    y + row
                };
                for col in 0..w {
                    let from = ((from_row * width + x + col) as usize)
                        * TextureArrayBuilder::TEXEL;
                    let to = (((dy + row) * size + dx + col) as usize)
                        * TextureArrayBuilder::TEXEL;
                    let (Some(&[r, g, b, a]), Some([dr, dg, db, da])) = (
                        pixels.get(from..from + TextureArrayBuilder::TEXEL),
                        canvas.get_mut(to..to + TextureArrayBuilder::TEXEL),
                    ) else {
                        continue;
                    };
                    // Straight-alpha "over": the canvas shows only where the source leaves it
                    // uncovered, and colors are divided back out of the combined coverage so a
                    // translucent texel on the empty canvas keeps its own color.
                    let cover = u32::from(a);
                    let below = u32::from(*da) * (255 - cover) / 255;
                    let alpha = cover + below;
                    let color = [scale(r, tr), scale(g, tg), scale(b, tb)];
                    for (d, c) in [dr, dg, db].into_iter().zip(color) {
                        *d = ((u32::from(c) * cover
                            + u32::from(*d) * below
                            + alpha / 2)
                            / alpha.max(1)) as u8;
                    }
                    *da = alpha as u8;
                }
            }
        }
        let image = Image::new(
            Extent3d {
                width: size,
                height: size,
                depth_or_array_layers: 1,
            },
            TextureDimension::D2,
            canvas,
            TextureFormat::Rgba8UnormSrgb,
            RenderAssetUsages::MAIN_WORLD,
        );
        self.push(id, &image, None)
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
        let mut layers = self.layers;
        if layers.is_empty() {
            layers.push(
                TextureLayer::builder()
                    .pixels(vec![0u8; (size * size) as usize * Self::TEXEL])
                    .animation([1, 1])
                    .build(),
            );
        }
        let mut data = Vec::new();
        let mut animations = Vec::with_capacity(layers.len());
        let mut emissions = Vec::with_capacity(layers.len());
        for layer in layers {
            animations.push(layer.animation);
            emissions.push(layer.emission);
            layer.append_mips(size as usize, &mut data);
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
        // Merged quads tile past UV 1. Filter between mip levels, but keep each
        // lookup on one texel so a grass side's green top cannot bleed into its bottom.
        image.sampler = ImageSampler::Descriptor(ImageSamplerDescriptor {
            address_mode_u: ImageAddressMode::Repeat,
            address_mode_v: ImageAddressMode::Repeat,
            mag_filter: ImageFilterMode::Nearest,
            min_filter: ImageFilterMode::Nearest,
            mipmap_filter: ImageFilterMode::Linear,
            ..ImageSamplerDescriptor::default()
        });
        TextureArray {
            image,
            table: TextureTable(self.table),
            animations,
            emissions,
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
    /// `[strength, threshold]` per layer, indexed by layer; zero where nothing glows.
    pub emissions: Vec<[f32; 2]>,
}

impl TextureArray {
    /// Animated textures listed in a layer-limit error.
    const LARGEST_SHOWN: usize = 3;

    /// Bake one representative ground color per logical layer before GPU paging.
    pub(crate) fn layer_albedos(&self) -> std::sync::Arc<[[u8; 3]]> {
        let data = self.image.data.as_deref().expect("assembled RGBA8 array");
        // Each layer ends with one texel even for cutouts and animated strips.
        let stride = data.len() / self.animations.len();
        let mut colors: Vec<_> = data
            .chunks_exact(stride)
            .map(|layer| {
                let [r, g, b, _] = *layer.last_chunk().expect("final mip");
                [r, g, b]
            })
            .collect();
        // A strip has one shared frame duration. Average its linear radiance
        // once, leaving the actual mips untouched for animated voxel and landmark draws.
        for texture in self.table.0.values() {
            let start = usize::from(texture.base_layer);
            let Some(&[count, _]) = self.animations.get(start) else {
                continue;
            };
            if count > 1
                && let Some(frames) =
                    colors.get_mut(start..start + count as usize)
            {
                let sum = frames
                    .iter()
                    .map(|&[r, g, b]| {
                        LinearRgba::from(Srgba::rgb_u8(r, g, b)).to_vec3()
                    })
                    .sum::<bevy::math::Vec3>();
                let mean = LinearRgba::from_vec3(sum / count as f32);
                frames.fill(Srgba::from(mean).to_u8_array_no_alpha());
            }
        }
        colors.into()
    }

    /// Borrows the original-resolution RGBA8 texels at the start of a layer's mip chain.
    pub(crate) fn base_texels(&self, layer: u16) -> Option<&[[u8; 4]]> {
        let (texels, _) = self.image.data.as_deref()?.as_chunks::<4>();
        let layers =
            self.image.texture_descriptor.size.depth_or_array_layers as usize;
        let stride = texels.len().checked_div(layers)?;
        let start = usize::from(layer) * stride;
        let edge = self.image.width() as usize;
        texels.get(start..start + edge * edge)
    }

    /// Checks the layer count against the device limit `device_limit`, capped at the
    /// layers a packed voxel vertex can address.
    ///
    /// # Errors
    /// [`ContentError::TooManyLayers`], naming the animated textures with
    /// the most frames, since frames are what usually exhausts layers.
    pub fn check_layers(&self, device_limit: u32) -> Result<(), ContentError> {
        let limit = device_limit.min(TextureRef::MAX_LAYERS);
        let layers = self.image.texture_descriptor.size.depth_or_array_layers;
        if layers <= limit {
            return Ok(());
        }
        let mut animated: Vec<(u32, String)> = self
            .table
            .0
            .iter()
            .filter_map(|(id, texture)| {
                let [frames, _] =
                    self.animations.get(usize::from(texture.base_layer))?;
                (*frames > 1).then(|| (*frames, id.to_string()))
            })
            .collect();
        animated.sort_unstable_by(|a, b| b.cmp(a));
        let largest: Vec<String> = animated
            .iter()
            .take(TextureArray::LARGEST_SHOWN)
            .map(|(frames, id)| format!("{id} ({frames} frames)"))
            .collect();
        Err(ContentError::TooManyLayers {
            layers,
            limit,
            largest: if largest.is_empty() {
                "none".to_owned()
            } else {
                largest.join(", ")
            },
        })
    }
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
    use crate::OpaqueTexels;
    use bevy::asset::RenderAssetUsages;
    use bevy::image::Image;
    use bevy::math::{Vec2, Vec3};
    use bevy::render::render_resource::{
        Extent3d, TextureDimension, TextureFormat,
    };
    use voxel_block::{ResourceLocation, TextureRef};

    use super::*;
    use crate::ContentError;

    /// Metadata of a strip animated at `ticks` per frame.
    fn animated(ticks: u32) -> McMeta {
        McMeta::builder()
            .animation(voxel_block::AnimationMeta {
                frametime: ticks,
                other: std::collections::BTreeMap::new(),
            })
            .build()
    }

    /// Texture id `block/<name>`.
    fn id(name: &str) -> ResourceLocation {
        format!("block/{name}").parse().unwrap()
    }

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

    /// Paging must never alias any of the seventeen leaf textures to the generic canopy.
    #[test]
    fn paging_preserves_all_leaf_layers() {
        let mut builder = TextureArrayBuilder::default();
        builder.push(&id("canopy"), &image(2, 2, 0), None).unwrap();
        let leaves = (1..=17).map(|i| id(&format!("tree_{i}_leaves")));
        for (i, leaf) in leaves.clone().enumerate() {
            builder
                .push(&leaf, &image(2, 2, i as u8 + 1), None)
                .unwrap();
        }
        let built = builder.finish();
        let pages = TexturePages::split(built.image, 16, 2).unwrap();
        let data =
            [pages.first.data.unwrap(), pages.rest.unwrap().data.unwrap()]
                .concat();
        for (i, leaf) in leaves.enumerate() {
            let layer = usize::from(built.table.get(&leaf).unwrap().base_layer);
            assert_eq!(layer, i + 1);
            assert_eq!(data[layer * (4 + 1) * 4], i as u8 + 1);
        }
    }

    #[test]
    fn rejects_mismatched_texture_size() {
        let mut b = TextureArrayBuilder::default();
        b.push(&id("a"), &image(128, 128, 1), None).unwrap();
        let err = b.push(&id("b"), &image(64, 64, 1), None).unwrap_err();
        assert!(
            matches!(err, ContentError::TextureSize { ref texture, .. } if texture == "horizon:block/b")
        );
        assert!(err.to_string().contains("`horizon:block/b`"));
    }

    /// Declared emission reaches every frame layer of its texture; other layers stay dark.
    #[test]
    fn emission_reaches_every_frame_of_its_layer() {
        let mut b = TextureArrayBuilder::default();
        b.push(&id("stick"), &image(16, 16, 1), None).unwrap();
        let mut flame = animated(2);
        flame.emission = Some(voxel_block::EmissionMeta {
            strength: 6.0,
            threshold: 0.55,
        });
        b.push(&id("flame"), &image(16, 32, 2), Some(&flame))
            .unwrap();
        let built = b.finish();
        assert_eq!(built.emissions, vec![[0.0, 0.0], [6.0, 0.55], [6.0, 0.55]]);
    }

    #[test]
    fn anim_strip_occupies_consecutive_layers() {
        let mut b = TextureArrayBuilder::default();
        b.push(&id("a"), &image(128, 128, 1), None).unwrap();
        b.push(&id("water"), &image(128, 1024, 2), Some(&animated(3)))
            .unwrap();
        let built = b.finish();
        let (array, table) = (built.image, built.table);
        assert_eq!(table.get(&id("water")), Some(TextureRef { base_layer: 1 }));
        assert_eq!(array.texture_descriptor.size.depth_or_array_layers, 9);
        assert_eq!(array.texture_descriptor.mip_level_count, 8);
    }

    #[test]
    fn animation_table_covers_every_layer() {
        let mut b = TextureArrayBuilder::default();
        b.push(&id("a"), &image(128, 128, 1), None).unwrap();
        b.push(&id("water"), &image(128, 1024, 2), Some(&animated(3)))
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
            .push(&id("w"), &image(128, 200, 1), Some(&animated(2)))
            .unwrap_err();
        assert!(matches!(err, ContentError::BadAnimStrip { .. }));
    }

    /// Mips halve the edge evenly down to one texel, so odd sizes are refused.
    #[test]
    fn edge_must_be_a_power_of_two() {
        let mut b = TextureArrayBuilder::default();
        let err = b.push(&id("odd"), &image(48, 48, 1), None).unwrap_err();
        assert!(matches!(
            err,
            ContentError::TextureSize { expected, .. } if expected == UVec2::splat(64)
        ));
    }

    #[test]
    fn still_texture_must_be_square() {
        let mut b = TextureArrayBuilder::default();
        let err = b.push(&id("tall"), &image(128, 256, 1), None).unwrap_err();
        assert!(matches!(err, ContentError::TextureSize { .. }));
    }

    /// Too many layers name the count, the limit and the largest
    /// animation; a fitting array passes.
    #[test]
    fn layer_limit_error_names_counts() {
        let mut b = TextureArrayBuilder::default();
        b.push(&id("a"), &image(128, 128, 1), None).unwrap();
        b.push(&id("water"), &image(128, 1024, 2), Some(&animated(3)))
            .unwrap();
        let built = b.finish();
        built.check_layers(9).unwrap();
        let err = built.check_layers(8).unwrap_err();
        assert!(
            matches!(
                err,
                ContentError::TooManyLayers {
                    layers: 9,
                    limit: 8,
                    ..
                }
            ),
            "{err}"
        );
        assert!(
            err.to_string().contains("horizon:block/water (8 frames)"),
            "{err}"
        );
    }

    /// Layers past the packed vertex's 12-bit layer field fail at load even on a generous GPU.
    #[test]
    fn layer_limit_never_exceeds_the_packed_layer_field() {
        let mut b = TextureArrayBuilder::default();
        // Strips hold at most 255 frames; 17 of them overflow 4096 layers.
        for i in 0..17 {
            b.push(
                &id(&format!("t{i}")),
                &image(1, 255, 1),
                Some(&animated(1)),
            )
            .unwrap();
        }
        let err = b.finish().check_layers(u32::MAX).unwrap_err();
        assert!(
            matches!(
                err,
                ContentError::TooManyLayers {
                    layers: 4335,
                    limit: 4096,
                    ..
                }
            ),
            "{err}"
        );
    }

    /// Tile merged quads without blending opposite edges within a mip level.
    #[test]
    fn tiled_sampler_blends_only_between_mip_levels() {
        let mut b = TextureArrayBuilder::default();
        b.push(&id("a"), &image(4, 4, 1), None).unwrap();
        let ImageSampler::Descriptor(d) = b.finish().image.sampler else {
            panic!("expected an explicit sampler");
        };
        assert_eq!(
            (d.address_mode_u, d.address_mode_v),
            (ImageAddressMode::Repeat, ImageAddressMode::Repeat)
        );
        assert_eq!(d.mag_filter, ImageFilterMode::Nearest);
        assert_eq!(d.min_filter, ImageFilterMode::Nearest);
        assert_eq!(d.mipmap_filter, ImageFilterMode::Linear);
    }

    /// A tinted overlay covers its base only where opaque, a flipped atlas region
    /// lands at its offset, a translucent source keeps its color on the empty
    /// canvas, and bad regions name the composite.
    #[test]
    fn composites_tint_flip_and_place_regions() {
        use voxel_block::{CompositeLayer, CompositeTextureFile};

        // A 2x2 atlas whose rows are 10 and 20, and an overlay opaque only on top.
        let mut atlas = image(2, 2, 10);
        atlas.data.as_mut().unwrap()[8..]
            .copy_from_slice(&[20, 20, 20, 255, 20, 20, 20, 255]);
        let mut overlay = image(2, 2, 200);
        overlay.data.as_mut().unwrap()[8..].fill(0);
        let base = image(2, 2, 100);
        let mut glass = image(2, 2, 200);
        for alpha in glass.data.as_mut().unwrap().iter_mut().skip(3).step_by(4)
        {
            *alpha = 128;
        }
        let sources = [
            (id("base"), base),
            (id("overlay"), overlay),
            (id("atlas"), atlas),
            (id("glass"), glass),
        ];
        let source = |name: &ResourceLocation| {
            sources
                .iter()
                .find(|(id, _)| id == name)
                .map(|(_, image)| image)
        };
        let file = CompositeTextureFile {
            layers: vec![
                CompositeLayer::builder().texture(id("base")).build(),
                CompositeLayer::builder()
                    .texture(id("overlay"))
                    .tint([255, 128, 0])
                    .build(),
                CompositeLayer::builder()
                    .texture(id("atlas"))
                    .region([1, 0, 1, 2])
                    .at([0, 0])
                    .flip_y(true)
                    .build(),
            ],
        };
        let mut b = TextureArrayBuilder::default();
        b.push(&id("still"), &image(2, 2, 1), None).unwrap();
        b.push_composite(&id("mix"), &file, source).unwrap();
        let veil = CompositeTextureFile {
            layers: vec![
                CompositeLayer::builder().texture(id("glass")).build(),
            ],
        };
        b.push_composite(&id("veil"), &veil, source).unwrap();
        let data = b.finish().image.data.unwrap();
        // Layer 2 starts after two 2x2 + 1x1 mip chains.
        assert_eq!(&data[10 * 4..14 * 4], [200, 200, 200, 128].repeat(4));
        // Layer 1 starts after layer 0's 2x2 + 1x1 mip chain.
        let mix = &data[5 * 4..9 * 4];
        assert_eq!(
            mix,
            &[
                20, 20, 20, 255, 200, 100, 0,
                255, // flipped atlas, tinted overlay
                10, 10, 10, 255, 100, 100, 100,
                255, // flipped atlas, base
            ]
        );
        let outside = CompositeTextureFile {
            layers: vec![
                CompositeLayer::builder()
                    .texture(id("atlas"))
                    .region([1, 1, 2, 1])
                    .build(),
            ],
        };
        let err = TextureArrayBuilder::default()
            .push_composite(&id("bad"), &outside, source)
            .unwrap_err();
        assert!(matches!(err, ContentError::Composite { .. }), "{err}");
        let mut sized = TextureArrayBuilder::default();
        sized.push(&id("still"), &image(2, 2, 1), None).unwrap();
        let err = sized
            .push_composite(&id("bad"), &outside, source)
            .unwrap_err();
        assert!(err.to_string().contains("horizon:block/bad"), "{err}");
        let err = sized
            .push_composite(&id("still"), &file, source)
            .unwrap_err();
        assert!(err.to_string().contains("already"), "{err}");
    }

    /// Only grid cells whose face texel is opaque are offered, following the face's own UVs.
    #[test]
    fn covering_follows_each_faces_uvs_to_opaque_texels() {
        // A 2x2 layer whose only opaque texel is the top-right one (x = 1, row 0).
        let mut pixels = [0_u8; 16];
        pixels[7] = 255;
        let mut b = TextureArrayBuilder::default();
        b.push(
            &id("dot"),
            &Image::new(
                Extent3d {
                    width: 2,
                    height: 2,
                    depth_or_array_layers: 1,
                },
                TextureDimension::D2,
                pixels.to_vec(),
                TextureFormat::Rgba8UnormSrgb,
                RenderAssetUsages::all(),
            ),
            None,
        )
        .unwrap();
        let opaque = OpaqueTexels::from(&b.finish());
        let face = |uvs| {
            voxel_block::BlockState::builder()
                .block(1)
                .faces(vec![
                    voxel_block::BakedFace::builder()
                        .corners([Vec3::ZERO, Vec3::X, Vec3::ONE, Vec3::Y])
                        .uvs(uvs)
                        .normal(Vec3::NEG_Z)
                        .texture(TextureRef { base_layer: 0 })
                        .build(),
                ])
                .build()
        };
        // Upright, the top-right texel sits at the top-right grid cell (x = 1, y = 1).
        let upright = [Vec2::Y, Vec2::ONE, Vec2::X, Vec2::ZERO];
        assert_eq!(opaque.covering(&face(upright)), [3]);
        // Mirrored horizontally, it moves to the top-left cell.
        let mirrored = [Vec2::ONE, Vec2::Y, Vec2::ZERO, Vec2::X];
        assert_eq!(opaque.covering(&face(mirrored)), [2]);
        assert!(OpaqueTexels::default().covering(&face(upright)).is_empty());
    }

    /// A custom animated ground surface contributes every frame in linear light.
    #[test]
    fn horizon_albedo_averages_the_animation_without_rewriting_frames() {
        let mut builder = TextureArrayBuilder::default();
        builder.push(&id("still"), &image(1, 1, 50), None).unwrap();
        let mut strip = image(1, 2, 0);
        strip.data.as_mut().unwrap()[4..].fill(255);
        builder
            .push(&id("blink"), &strip, Some(&animated(3)))
            .unwrap();
        let array = builder.finish();
        // Equal frame durations give 50% linear grey, not 50% sRGB.
        assert_eq!(&*array.layer_albedos(), &[[50; 3], [188; 3], [188; 3]]);
        assert_eq!(array.base_texels(1), Some([[0, 0, 0, 255]].as_slice()));
        assert_eq!(array.base_texels(2), Some([[255; 4]].as_slice()));
    }

    /// Verify spatial filtering independently of the animation's time average.
    #[test]
    fn mip_chain_averages_texels() {
        let mut b = TextureArrayBuilder::default();
        b.push(&id("grey"), &image(4, 4, 100), None).unwrap();
        // Split the second layer evenly between two colors and leave the
        // last frame white. Neither the first nor the last base texel is the mean.
        let mut strip = image(4, 8, 255);
        let (pixels, _) = strip.data.as_mut().unwrap().as_chunks_mut::<4>();
        pixels[..8].fill([64, 128, 160, 255]);
        pixels[8..16].fill([32, 224, 0, 255]);
        b.push(&id("strip"), &strip, Some(&animated(2))).unwrap();
        let array = b.finish();
        // The GPU still consumes the original mips of each distinct frame.
        assert_eq!(array.layer_albedos()[0], [100; 3]);
        // Each layer retains its complete 4x4 + 2x2 + 1x1 RGBA8 chain.
        let data = array.image.data.unwrap();
        assert_eq!(data.len(), 3 * (16 + 4 + 1) * 4);
        assert_eq!(&data[80..84], &[100, 100, 100, 255]);
        assert_eq!(&data[164..168], &[48, 176, 80, 255]);
        assert_eq!(&data[248..252], &[255; 4]);
    }
}
