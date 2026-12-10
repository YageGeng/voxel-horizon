//! Inventory images shared by every slot holding the same item: sprites as drawn, blocks
//! rendered isometrically, and element items such as tools in their `gui` pose.

use bevy::asset::RenderAssetUsages;
use bevy::image::ImageSampler;
use bevy::math::USizeVec2;
use bevy::prelude::*;
use bevy::render::render_resource::{
    Extent3d, TextureDimension, TextureFormat,
};
use voxel_block::{BakedFace, BlockRegistry, DisplayTransform, TextureRef};
use voxel_inventory::Item;

use crate::{ItemRegistry, TextureArray};

/// Content-pack inventory images indexed by item number, each beside the item it shows.
#[derive(Debug, Default, Resource)]
pub struct ItemIcons(Vec<(Item, Option<Handle<Image>>)>);

impl ItemIcons {
    /// Returns the shared image of this item, or none for items the pack did not issue.
    #[must_use]
    pub fn get(&self, item: Item) -> Option<&Handle<Image>> {
        let (issued, icon) =
            self.0.get(usize::from(item.id().checked_sub(1)?))?;
        (*issued == item).then_some(icon.as_ref()?)
    }

    /// Shows sprites as they are and renders one stable pose per block or element item, while
    /// the packed texture array is still on the CPU.
    pub(crate) fn bake(
        blocks: &BlockRegistry,
        items: &ItemRegistry,
        textures: &TextureArray,
        images: &mut Assets<Image>,
    ) -> Self {
        let icons: Vec<_> = items
            .iter()
            .map(|def| {
                let image = match (def.model.sprite, def.block) {
                    (Some(sprite), _) => Self::sprite(textures, sprite),
                    (None, block) => Some(
                        IconCanvas::builder()
                            .textures(textures)
                            .registry(blocks)
                            .view(if block.is_some() {
                                IconView::Block
                            } else {
                                IconView::Posed(def.model.display.gui)
                            })
                            .pixels(vec![[0; 4]; IconCanvas::PIXELS])
                            .depths(vec![f32::NEG_INFINITY; IconCanvas::PIXELS])
                            .build()
                            .render(&def.model.faces),
                    ),
                };
                (def.item, image.map(|image| images.add(image)))
            })
            .collect();
        tracing::debug!(
            "baked {} inventory icons from the loaded item models",
            icons.len()
        );
        Self(icons)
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

/// A small orthographic rasterizer over the packed RGBA8 texture layers.
#[derive(typed_builder::TypedBuilder)]
struct IconCanvas<'a> {
    textures: &'a TextureArray,
    /// Resolves each face's paint index to its tint and lighting.
    registry: &'a BlockRegistry,
    view: IconView,
    pixels: Vec<[u8; 4]>,
    depths: Vec<f32>,
}

impl IconCanvas<'_> {
    const EDGE: usize = 64;
    const PIXELS: usize = Self::EDGE * Self::EDGE;

    /// Centers the model's faces in the icon and paints those turned toward the viewer.
    fn render(mut self, faces: &[BakedFace]) -> Image {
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
        let mut image = Image::new(
            Extent3d {
                width: Self::EDGE as u32,
                height: Self::EDGE as u32,
                depth_or_array_layers: 1,
            },
            TextureDimension::D2,
            self.pixels.into_flattened(),
            TextureFormat::Rgba8UnormSrgb,
            RenderAssetUsages::default(),
        );
        image.sampler = ImageSampler::nearest();
        image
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
        let Some(texels) = self.textures.base_texels(face.texture.base_layer)
        else {
            return;
        };

        // A brighter top and two differently lit sides make equally textured cube faces legible.
        let paint = self.registry.paint(face.paint);
        let normal = self.view.normal(face.normal);
        let light = if paint.shade {
            (normal * normal).dot(Vec3::new(0.72, 1.0, 0.86))
        } else {
            1.0
        };
        let tint =
            Vec3::from_array(paint.tint.map(f32::from)) * (light / 255.0);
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
                let xy = (uv.rem_euclid(Vec2::ONE) * edge as f32)
                    .as_usizevec2()
                    .min(USizeVec2::splat(edge - 1));
                if let Some(&[r, g, b, alpha]) = texels.get(xy.y * edge + xy.x)
                    && alpha != 0
                {
                    let rgb = Vec3::from_array([r, g, b].map(f32::from)) * tint;
                    let [r, g, b] = rgb.round().as_u8vec3().to_array();
                    *pixel = [r, g, b, alpha];
                    *depth = z;
                }
            }
        }
    }
}
