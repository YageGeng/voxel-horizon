//! Inventory images shared by every slot holding the same item: sprites as drawn, blocks
//! rendered isometrically, and element items such as tools in their `gui` pose.

use std::{collections::HashMap, sync::Arc};

use bevy::asset::RenderAssetUsages;
use bevy::image::ImageSampler;
use bevy::math::USizeVec2;
use bevy::prelude::*;
use bevy::render::render_resource::{
    Extent3d, TextureDimension, TextureFormat,
};
use voxel_block::{
    BakedFace, BiomeTint, BlockRegistry, DisplayTransform, Layer, TextureRef,
};
use voxel_inventory::Item;

use crate::{ItemRegistry, TextureArray};

/// The viewer's current column and sRGB material palette. This key is private
/// to presentation and is never stored on a stack, chunk or network message.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct IconTint {
    pub biome: u8,
    pub colors: [[u8; 3]; 3],
}

impl IconTint {
    /// Read the same grass, foliage and water columns as the GPU palette.
    fn linear(self, role: BiomeTint) -> Vec3 {
        let [grass, leaves, water] = self.colors;
        let [r, g, b] = match role {
            BiomeTint::Grass | BiomeTint::Turf => grass,
            BiomeTint::Foliage => leaves,
            BiomeTint::Water => water,
        };
        LinearRgba::from(Srgba::rgb_u8(r, g, b)).to_vec3()
    }
}

/// A shared projection and the pixels whose pigment depends on a local swatch.
/// Grouping equal ramps avoids reprojecting 3D models on the first inventory frame.
#[derive(Debug)]
struct Icon {
    fixed: Handle<Image>,
    shades: HashMap<IconShade, Vec<u16>>,
}

/// Linear material = base + factor * biome colour. Exact float bits make equal
/// lighting and texture samples share a single conversion back to sRGB.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
struct IconShade {
    role: BiomeTint,
    base: [u32; 3],
    factor: [u32; 3],
}

impl IconShade {
    /// Encode the final linear colour once after texture, mask and light multiplication.
    fn encode(color: Vec3) -> [u8; 3] {
        (color
            .clamp(Vec3::ZERO, Vec3::ONE)
            .map(Srgba::gamma_function_inverse)
            * 255.)
            .round()
            .as_u8vec3()
            .to_array()
    }

    /// Resolve a palette entry without accumulating rounding error from its fixed preview.
    fn resolve(self, tint: IconTint) -> [u8; 3] {
        let base = Vec3::from_array(self.base.map(f32::from_bits));
        let factor = Vec3::from_array(self.factor.map(f32::from_bits));
        Self::encode(base + factor * tint.linear(self.role))
    }
}

/// Shared fixed icons and the visible subset of biome-tinted images.
#[derive(Debug, Default, Resource)]
pub struct ItemIcons {
    fixed: Vec<(Item, Option<Arc<Icon>>)>,
    tinted: HashMap<(Item, IconTint), Handle<Image>>,
}

impl ItemIcons {
    /// Reject stale handles even when they happen to reuse a current item number.
    fn icon(&self, item: Item) -> Option<&Icon> {
        let (issued, icon) =
            self.fixed.get(usize::from(item.id().checked_sub(1)?))?;
        (*issued == item).then_some(icon.as_deref()?)
    }

    /// Fixed preview for classic rendering, missing columns and models without a mask.
    #[must_use]
    pub fn get(&self, item: Item) -> Option<&Handle<Image>> {
        Some(&self.icon(item)?.fixed)
    }

    /// Recolour an actually visible (item, biome) pair once, reusing the baked
    /// silhouette, alpha, fixed petals and frost without retaining raw texture layers.
    pub fn for_biome(
        &mut self,
        item: Item,
        tint: Option<IconTint>,
        images: &mut Assets<Image>,
    ) -> Option<Handle<Image>> {
        let Some(tint) = tint else {
            return self.get(item).cloned();
        };
        let key = (item, tint);
        if let Some(handle) = self.tinted.get(&key) {
            return Some(handle.clone());
        }
        let icon = self.icon(item)?;
        if icon.shades.is_empty() {
            return Some(icon.fixed.clone());
        }
        let mut image = images.get(&icon.fixed)?.clone();
        let pixels = image.data.as_deref_mut()?.as_chunks_mut::<4>().0;
        for (&shade, offsets) in &icon.shades {
            let rgb = shade.resolve(tint);
            for &index in offsets {
                if let Some([r, g, b, _]) = pixels.get_mut(usize::from(index)) {
                    [*r, *g, *b] = rgb;
                }
            }
        }
        let handle = images.add(image);
        self.tinted.insert(key, handle.clone());
        Some(handle)
    }

    /// Release world-specific images without invalidating the pack's fixed icons.
    pub fn clear_tints(&mut self) {
        self.tinted.clear();
    }

    /// Bake each distinct projection once while the texture array is on the CPU.
    pub(crate) fn bake(
        blocks: &BlockRegistry,
        items: &ItemRegistry,
        textures: &TextureArray,
        images: &mut Assets<Image>,
    ) -> Self {
        let mut shared = HashMap::<_, Arc<Icon>>::new();
        let mut fixed = Vec::new();
        for def in items.iter() {
            if let Some(icon) = shared.get(&def.model_id) {
                fixed.push((def.item, Some(Arc::clone(icon))));
                continue;
            }
            let model = &def.model;
            let icon = if let Some(sprite) = model.sprite {
                Self::sprite(textures, sprite).map(|image| Icon {
                    fixed: images.add(image),
                    shades: HashMap::new(),
                })
            } else {
                let view = if def.block.is_some() {
                    IconView::Block
                } else {
                    IconView::Posed(model.display.gui)
                };
                let trim = def.block.is_some()
                    && (model.layer == Layer::Cutout
                        || model
                            .faces
                            .first()
                            .is_some_and(|face| face.voxel.is_some()));
                Some(
                    IconCanvas::builder()
                        .registry(blocks)
                        .textures(textures)
                        .view(view)
                        .pixels(vec![[0; 4]; IconCanvas::PIXELS])
                        .depths(vec![f32::NEG_INFINITY; IconCanvas::PIXELS])
                        .build()
                        .render(&model.faces, trim, images),
                )
            }
            .map(Arc::new);
            if let Some(icon) = &icon {
                shared.insert(def.model_id, Arc::clone(icon));
            }
            fixed.push((def.item, icon));
        }
        tracing::debug!(
            "baked {} distinct inventory icons for {} items",
            shared.len(),
            fixed.len()
        );
        Self {
            fixed,
            tinted: HashMap::new(),
        }
    }

    /// The sprite's original-resolution texels; the nearest sampler keeps them sharp when the
    /// HUD enlarges the icon.
    fn sprite(textures: &TextureArray, sprite: TextureRef) -> Option<Image> {
        let texels = textures.base_texels(sprite.base_layer)?;
        let edge = textures.image.width();
        let mut image = Image::new(
            Extent3d {
                width: edge,
                height: edge,
                depth_or_array_layers: 1,
            },
            TextureDimension::D2,
            texels.to_vec().into_flattened(),
            TextureFormat::Rgba8UnormSrgb,
            RenderAssetUsages::default(),
        );
        image.sampler = ImageSampler::nearest();
        Some(image)
    }
}

/// How an icon looks at its model.
#[derive(Clone, Copy)]
enum IconView {
    /// The fixed isometric view of block items, top and two sides showing.
    Block,
    /// An element item turned by its `gui` pose, then seen from the front (+Z).
    Posed(DisplayTransform),
}

impl IconView {
    /// Maps a model point (cell units) to icon x right, y down, and depth toward the viewer.
    fn project(self, p: Vec3) -> Vec3 {
        match self {
            // 2:1 pixel diagonals.
            Self::Block => {
                Vec3::new(p.x - p.z, 0.5 * (p.x + p.z) - p.y, p.element_sum())
            },
            // Display poses act on the model centered on the origin.
            Self::Posed(pose) => {
                let q =
                    pose.rotation * ((p - 0.5) * pose.scale) + pose.translation;
                Vec3::new(q.x, -q.y, q.z)
            },
        }
    }

    /// A face normal in the viewer's frame, where +Z points at the viewer.
    fn normal(self, n: Vec3) -> Vec3 {
        match self {
            Self::Block => n,
            Self::Posed(pose) => pose.rotation * n,
        }
    }

    /// Whether a face with model normal `n` turns toward the viewer.
    fn faces_viewer(self, n: Vec3) -> bool {
        match self {
            Self::Block => n.element_sum() > f32::EPSILON,
            Self::Posed(_) => self.normal(n).z > f32::EPSILON,
        }
    }
}

/// Fixed linear pigment, optional biome contribution and first-frame texture.
#[derive(typed_builder::TypedBuilder)]
struct IconSurface<'a> {
    #[builder(default, setter(strip_option))]
    texels: Option<&'a [[u8; 4]]>,
    #[builder(default)]
    emission: [f32; 2],
    color: Vec3,
    /// Role, constant term and coefficient of the local swatch.
    #[builder(default)]
    tint: Option<(BiomeTint, Vec3, Vec3)>,
}

impl IconSurface<'_> {
    /// Apply the actual first-frame texel and emission response to both the
    /// fixed preview and the reusable, still-linear biome contribution.
    fn sample(
        &self,
        uv: Vec2,
        edge: usize,
    ) -> Option<([u8; 4], Option<IconShade>)> {
        let mut texture = Vec3::ONE;
        let mut alpha = 255;
        if let Some(pixels) = self.texels {
            let local = uv.rem_euclid(Vec2::ONE);
            let xy = (local * edge as f32)
                .as_usizevec2()
                .min(USizeVec2::splat(edge - 1));
            let &[r, g, b, a] = pixels.get(xy.y * edge + xy.x)?;
            if a == 0 {
                return None;
            }
            alpha = if matches!(self.tint, Some((BiomeTint::Water, _, _))) {
                // Match the still-water preview's outline in voxel.wesl.
                if local.min(Vec2::ONE - local).min_element() < 0.035 {
                    199
                } else {
                    107
                }
            } else {
                a
            };
            let texel = LinearRgba::from(Srgba::rgb_u8(r, g, b)).to_vec3();
            let [strength, threshold] = self.emission;
            let t = ((texel.max_element() - threshold) / 0.15).clamp(0., 1.);
            texture = texel * (1. + strength * t * t * (3. - 2. * t));
        }
        let [r, g, b] = IconShade::encode(self.color * texture);
        let shade = self.tint.map(|(role, base, factor)| IconShade {
            role,
            base: (base * texture).to_array().map(f32::to_bits),
            factor: (factor * texture).to_array().map(f32::to_bits),
        });
        Some(([r, g, b, alpha], shade))
    }
}

/// A small orthographic rasterizer over packed texture layers and solid voxel faces.
#[derive(typed_builder::TypedBuilder)]
struct IconCanvas<'a> {
    textures: &'a TextureArray,
    registry: &'a BlockRegistry,
    /// Allocate this temporary plane only when a visible sample has a biome mask.
    #[builder(default)]
    shades: Vec<Option<IconShade>>,
    view: IconView,
    pixels: Vec<[u8; 4]>,
    depths: Vec<f32>,
}

impl<'a> IconCanvas<'a> {
    const EDGE: usize = 64;
    const PIXELS: usize = Self::EDGE * Self::EDGE;

    /// Centers the model's faces in the icon and paints those turned toward the viewer.
    fn render(
        mut self,
        faces: &[BakedFace],
        cutout: bool,
        images: &mut Assets<Image>,
    ) -> Icon {
        let bounds = faces.iter().flat_map(|face| face.corners).fold(
            Rect::EMPTY,
            |bounds, point| {
                bounds.union_point(self.view.project(point).truncate())
            },
        );
        let extent = bounds.size().max_element();
        if extent > f32::EPSILON {
            // Fit the longer axis with a one-pixel gutter, preserving the model's aspect ratio.
            let scale = (Self::EDGE as f32 - 2.0) / extent;
            let offset =
                Vec2::splat(Self::EDGE as f32 * 0.5) - bounds.center() * scale;
            for face in faces {
                if self.view.faces_viewer(face.normal) {
                    self.draw(face, scale, offset);
                }
            }
        }
        // Cropping transparent margins lets thin plants fill a slot without
        // resampling their material or changing their size in the world.
        let edge = if cutout {
            self.trim_transparent_border()
        } else {
            Self::EDGE
        };
        let mut image = Image::new(
            Extent3d {
                width: edge as u32,
                height: edge as u32,
                depth_or_array_layers: 1,
            },
            TextureDimension::D2,
            self.pixels.into_flattened(),
            TextureFormat::Rgba8UnormSrgb,
            RenderAssetUsages::default(),
        );
        image.sampler = ImageSampler::nearest();
        let mut shades = HashMap::<IconShade, Vec<u16>>::new();
        for (index, shade) in self.shades.into_iter().enumerate() {
            if let Some(shade) = shade {
                shades.entry(shade).or_default().push(index as u16);
            }
        }
        Icon {
            fixed: images.add(image),
            shades,
        }
    }

    /// Compacts a cutout into a square with a one-pixel gutter, reusing the canvas buffer.
    fn trim_transparent_border(&mut self) -> usize {
        let mut min = USizeVec2::splat(Self::EDGE);
        let mut max = USizeVec2::ZERO;
        for (i, pixel) in self.pixels.iter().enumerate() {
            if pixel[3] != 0 {
                let point = USizeVec2::new(i % Self::EDGE, i / Self::EDGE);
                min = min.min(point);
                max = max.max(point);
            }
        }
        if min.x > max.x {
            return Self::EDGE;
        }
        let edge = ((max - min).max_element() + 3).min(Self::EDGE);
        let start = ((min + max + USizeVec2::ONE) / 2)
            .saturating_sub(USizeVec2::splat(edge / 2))
            .min(USizeVec2::splat(Self::EDGE - edge));
        for row in 0..edge {
            // Each destination precedes its source, so later rows are still intact.
            let offset = (start.y + row) * Self::EDGE + start.x;
            self.pixels.copy_within(offset..offset + edge, row * edge);
            if !self.shades.is_empty() {
                self.shades.copy_within(offset..offset + edge, row * edge);
            }
        }
        self.pixels.truncate(edge * edge);
        self.shades.truncate(edge * edge);
        edge
    }

    /// Resolve the same fixed swatches, botanical masks and local terrain formula as WESL.
    fn surface(&self, face: &BakedFace) -> Option<IconSurface<'a>> {
        let paint = self.registry.paint(face.paint);
        let normal = self.view.normal(face.normal);
        let light = if paint.shade {
            (normal * normal).dot(Vec3::new(0.72, 1., 0.86))
        } else {
            1.
        };
        if let Some(voxel) = face.voxel {
            let [r, g, b, mask] = voxel.rgba.map(f32::from);
            let tint = voxel.tint.map(|role| {
                (role, Vec3::ZERO, Vec3::splat(light * mask / 255.))
            });
            return Some(
                IconSurface::builder()
                    .color(Vec3::new(r, g, b) * (light / 255.))
                    .tint(tint)
                    .build(),
            );
        }
        let [r, g, b] = paint.tint;
        let pigment = LinearRgba::from(Srgba::rgb_u8(r, g, b)).to_vec3();
        // The fixed isometric camera only sees the grass top and two full
        // green sides. Bottom faces are culled before the rasterizer runs.
        let factor =
            if paint.biome == Some(BiomeTint::Turf) && face.normal.y < 0.5 {
                Vec3::new(0.93, 0.97, 1.03) * light
            } else {
                Vec3::splat(light)
            };
        let tint = paint.biome.map(|role| {
            let strength = if role == BiomeTint::Foliage {
                0.11
            } else {
                1.0
            };
            (role, pigment * factor * (1. - strength), factor * strength)
        });
        let layer = face.texture.base_layer;
        Some(
            IconSurface::builder()
                .texels(self.textures.base_texels(layer)?)
                .emission(*self.textures.emissions.get(usize::from(layer))?)
                .color(pigment * factor)
                .tint(tint)
                .build(),
        )
    }

    /// Samples each covered pixel through the baked quad's affine UV and depth gradients.
    fn draw(&mut self, face: &BakedFace, scale: f32, offset: Vec2) {
        let [p0, p1, _, p3] = face.corners.map(|p| self.view.project(p));
        let right = p1 - p0;
        let up = p3 - p0;
        let basis =
            Mat2::from_cols(right.truncate() * scale, up.truncate() * scale);
        if basis.determinant().abs() <= f32::EPSILON {
            return;
        }
        let inverse = basis.inverse();
        let origin = p0.truncate() * scale + offset;
        let [uv0, uv1, _, uv3] = face.uvs;
        let edge = self.textures.image.width() as usize;
        let Some(surface) = self.surface(face) else {
            return;
        };
        // The extreme corners of the projected parallelogram bound every covered pixel.
        let min = (origin
            + basis.x_axis.min(Vec2::ZERO)
            + basis.y_axis.min(Vec2::ZERO))
        .floor();
        let max = (origin
            + basis.x_axis.max(Vec2::ZERO)
            + basis.y_axis.max(Vec2::ZERO))
        .ceil();
        let limit = Vec2::splat(Self::EDGE as f32);
        let min = min.clamp(Vec2::ZERO, limit).as_usizevec2();
        let max = max.clamp(Vec2::ZERO, limit).as_usizevec2();
        let (pixels, _) = self.pixels.as_chunks_mut::<{ IconCanvas::EDGE }>();
        let (depths, _) = self.depths.as_chunks_mut::<{ IconCanvas::EDGE }>();
        let rows = pixels.iter_mut().zip(depths);
        for (y, (pixels, depths)) in rows.enumerate().take(max.y).skip(min.y) {
            let row = pixels.iter_mut().zip(depths);
            for (x, (pixel, depth)) in row.enumerate().take(max.x).skip(min.x) {
                let center = Vec2::new(x as f32 + 0.5, y as f32 + 0.5);
                let local = inverse * (center - origin);
                if local.min_element() < 0.0 || local.max_element() > 1.0 {
                    continue;
                }
                let z = p0.z + local.x * right.z + local.y * up.z;
                if z < *depth {
                    continue;
                }
                // Packed layers repeat just like the world material, including UVs outside the unit square.
                let uv = uv0 + local.x * (uv1 - uv0) + local.y * (uv3 - uv0);
                if let Some((rgba, shade)) = surface.sample(uv, edge) {
                    *pixel = rgba;
                    *depth = z;
                    // A nearer petal can hide a tinted stem. Clear its mask too.
                    if shade.is_some() && self.shades.is_empty() {
                        self.shades.resize(Self::PIXELS, None);
                    }
                    if let Some(slot) = self.shades.get_mut(y * Self::EDGE + x)
                    {
                        *slot = shade;
                    }
                }
            }
        }
    }
}
