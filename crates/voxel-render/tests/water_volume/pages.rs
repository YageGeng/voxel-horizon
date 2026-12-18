//! Compare animated terrain, item, prepass and crack pixels across physical page layouts.

use std::sync::Arc;

use bevy::core_pipeline::{
    Core3dSystems, prepass::DepthPrepass, schedule::Core3d,
};
use bevy::mesh::MeshTag;
use bevy::render::render_resource::{
    Buffer, BufferDescriptor, BufferUsages, MapMode, PollType,
    TexelCopyBufferInfo, TexelCopyBufferLayout,
};
use bevy::render::renderer::{
    RenderAdapter, RenderAdapterInfo, RenderContext, RenderDevice, ViewQuery,
};
use bevy::render::settings::{WgpuFeatures, WgpuLimits};
use bevy::render::view::ViewDepthStencilTexture;
use bevy::time::TimeUpdateStrategy;
use voxel_assets::Blocks;
use voxel_block::{
    AnimationMeta, BlockDataFile, BlockStateFile, FromJson, Layer, ModelFile,
    RegistryBuilder,
};
use voxel_render::{CrackTarget, ItemSurface, MiningCracks};

use super::*;

// A whole Depth32Float row fits the GPU copy alignment with no padding.
pub(super) const SIZE: u32 = 64;

#[derive(Resource)]
pub(super) struct PrepassDepth(Buffer);

impl PrepassDepth {
    /// Copy only the prepass on the same device and view that draw the visible frame.
    pub(super) fn install(app: &mut App) {
        let render = app.sub_app_mut(RenderApp);
        let buffer = render.world().resource::<RenderDevice>().create_buffer(
            &BufferDescriptor {
                label: Some("voxel cutout depth"),
                size: u64::from(SIZE * SIZE * 4),
                usage: BufferUsages::COPY_DST | BufferUsages::MAP_READ,
                mapped_at_creation: false,
            },
        );
        render.insert_resource(PrepassDepth(buffer)).add_systems(
            Core3d,
            PrepassDepth::copy
                .after(Core3dSystems::Prepass)
                .before(Core3dSystems::MainPass),
        );
    }

    /// Capture the actual depth attachment before forward draws can fill any missing samples.
    fn copy(
        view: ViewQuery<'_, '_, &ViewDepthStencilTexture>,
        buffer: Res<'_, Self>,
        mut context: RenderContext<'_, '_>,
    ) {
        let texture = view.into_inner().texture();
        context.command_encoder().copy_texture_to_buffer(
            texture.as_image_copy(),
            TexelCopyBufferInfo {
                buffer: &buffer.0,
                layout: TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(4 * SIZE),
                    rows_per_image: None,
                },
            },
            texture.size(),
        );
    }

    /// Preserve reverse-Z values so the horizon checks can detect a false occlusion depth.
    pub(super) fn values(app: &App) -> Vec<f32> {
        let world = app.sub_app(RenderApp).world();
        let buffer = &world.resource::<Self>().0;
        let slice = buffer.slice(..);
        let (send, receive) = mpsc::channel();
        slice.map_async(MapMode::Read, move |result| {
            send.send(result).expect("readback receiver")
        });
        world
            .resource::<RenderDevice>()
            .poll(PollType::wait_indefinitely())
            .expect("GPU completion");
        receive.recv().expect("map callback").expect("mapped depth");
        let depths = slice
            .get_mapped_range()
            .expect("depth data")
            .as_chunks::<4>()
            .0
            .iter()
            .map(|depth| f32::from_le_bytes(*depth))
            .collect();
        buffer.unmap();
        depths
    }
}

/// A two-frame strip changes both hue and coverage across the requested boundary.
fn animated_pack(total: u32, boundary: u32) -> TextureArray {
    let mut builder = TextureArrayBuilder::default();
    let animation = McMeta::builder()
        .animation(AnimationMeta {
            frametime: 2,
            other: default(),
        })
        .build();
    let mut stages = 0;
    for layer in 0..total {
        if layer == boundary {
            continue;
        }
        let strip = layer == boundary - 1;
        let height = if strip { 8 } else { 4 };
        let mut pixels = Vec::new();
        let name = if strip {
            // Each frame covers alternate texels. One coarser mip would erase these stripes.
            for y in 0..8 {
                for x in 0..4 {
                    pixels.extend(match (y < 4, x % 2 == 0) {
                        (true, true) => [255, 0, 0, 255],
                        (false, false) => [0, 255, 0, 255],
                        _ => [0, 0, 0, 0],
                    });
                }
            }
            "block/strip".to_owned()
        } else if stages < 9 || layer == total - 1 {
            // Stages 0 and 9 occupy opposite pages and darken opposite halves of a block.
            let stage = stages;
            stages += 1;
            for y in 0..4 {
                let alpha = if (y < 2) == (stage == 0) { 255 } else { 0 };
                pixels.extend([0, 0, 255, alpha].repeat(4));
            }
            format!("block/destroy_stage_{stage}")
        } else {
            pixels = [0, 0, 255, 255].repeat(16);
            format!("block/other_{layer}")
        };
        let image = Image::new(
            Extent3d {
                width: 4,
                height,
                depth_or_array_layers: 1,
            },
            TextureDimension::D2,
            pixels,
            TextureFormat::Rgba8UnormSrgb,
            RenderAssetUsages::all(),
        );
        builder
            .push(
                &name.parse().expect("layer id"),
                &image,
                strip.then_some(&animation),
            )
            .expect("valid fixture layer");
    }
    builder.finish()
}

/// Only the selected blades stay opaque when the plain turf animation reaches its second frame.
fn turf_pack() -> TextureArray {
    let mut builder = TextureArrayBuilder::default();
    let animation = McMeta::builder()
        .animation(AnimationMeta {
            frametime: 2,
            other: default(),
        })
        .build();
    // One texel per frame isolates layer selection from UVs and filtering. Only stage 9 is opaque.
    for layer in 0..400 {
        let (name, pixels) = match layer {
            253 => ("block/turf".to_owned(), vec![255, 0, 0, 255, 0, 0, 0, 0]),
            255 => (
                "block/turf_top_blades".to_owned(),
                vec![255, 0, 0, 255, 0, 255, 0, 255],
            ),
            254 | 256 => continue,
            0..=9 => (
                format!("block/destroy_stage_{layer}"),
                vec![0, 0, 0, if layer == 9 { 255 } else { 0 }],
            ),
            _ => (format!("block/other_{layer}"), vec![0, 0, 255, 255]),
        };
        let image = Image::new(
            Extent3d {
                width: 1,
                height: pixels.len() as u32 / 4,
                depth_or_array_layers: 1,
            },
            TextureDimension::D2,
            pixels,
            TextureFormat::Rgba8UnormSrgb,
            RenderAssetUsages::all(),
        );
        builder
            .push(
                &name.parse().expect("layer id"),
                &image,
                (image.height() == 2).then_some(&animation),
            )
            .expect("valid turf layer");
    }
    builder.finish()
}

/// Test a single array, the ordinary split, a packed grid and a one-slice second view.
#[derive(Clone, Copy, Debug)]
enum Layout {
    Single,
    Split,
    Grid,
    SingleTail,
}

/// Only the painted world top should use the blades animation at the chosen cell.
#[derive(Clone, Copy, Debug)]
enum TurfFace {
    Top,
    HalfTop,
    SharedTexture,
    Side,
    Item,
}

impl Scene {
    /// Freeze the same camera, device settings and independent depth copy for both cutout fixtures.
    fn paged_cutout(
        limit: Option<u32>,
        build: impl FnOnce(&World) -> (TextureArray, u32),
    ) -> Self {
        let settings = WgpuSettings {
            // Match the game and also exercise the small-pack branch on capable hardware.
            disabled_features: Some(WgpuFeatures::TEXTURE_BINDING_ARRAY),
            constrained_limits: limit.map(|max_texture_array_layers| {
                WgpuLimits {
                    max_texture_array_layers,
                    ..WgpuLimits::unlimited()
                }
            }),
            ..default()
        };
        let mut scene =
            Self::with_array(&[View::Dry], UVec2::splat(SIZE), settings, build);
        scene.clear_fixture();
        scene
            .app
            .insert_resource(TimeUpdateStrategy::ManualDuration(
                Duration::ZERO,
            ));
        PrepassDepth::install(&mut scene.app);
        let world = scene.app.world_mut();
        let camera = scene.views.first().expect("one offscreen view").1;
        world.entity_mut(camera).insert((
            DepthPrepass,
            Transform::from_xyz(1., 0.5, 2.5),
            Projection::Orthographic(OrthographicProjection {
                scaling_mode: ScalingMode::FixedVertical {
                    viewport_height: 2.,
                },
                ..OrthographicProjection::default_3d()
            }),
        ));
        world
            .get_mut::<Camera>(camera)
            .expect("active camera")
            .clear_color = ClearColorConfig::Custom(Color::BLACK);
        scene
    }

    /// Use the real model baker so the mining overlay sees the authored face and paint.
    fn page_model(&mut self, block: &str, model: &str) {
        let world = self.app.world_mut();
        let textures = world.resource::<BlockTextures>();
        let id =
            |name: &str| name.parse::<ResourceLocation>().expect("fixture id");
        let state = BlockStateFile::from_json(
            r#"{"variants":{"":{"model":"block/sample"}}}"#,
        )
        .expect("state");
        let block = BlockDataFile::from_json(block).expect("cutout block");
        let model = ModelFile::from_json(model).expect("cutout face");
        let registry = RegistryBuilder::builder()
            .states(&[(id("sample"), state)].into())
            .data(&[(id("sample"), block)].into())
            .models(&[(id("block/sample"), model)].into())
            .textures(&textures.table)
            .tags(&default())
            .build()
            .build()
            .expect("animation fixture");
        world.insert_resource(Blocks(Arc::new(registry)));
    }

    /// Pair a masked world face with a tiled item and a matching real mining overlay.
    fn animated_pages(layout: Layout, limit: Option<u32>) -> Self {
        let mut scene = Self::paged_cutout(limit, |world| {
            let adapter = world.resource::<RenderAdapter>().limits();
            let limits = world.resource::<RenderDevice>().limits();
            if let Some(max_layers) = limit {
                assert_eq!(limits.max_texture_array_layers, max_layers);
            }
            let (total, boundary) = if limits.max_texture_array_layers >= 400 {
                (400, 256)
            } else {
                (16, 8)
            };
            let capacity = match layout {
                Layout::Single => total,
                Layout::Split => boundary,
                Layout::Grid => boundary / 2,
                Layout::SingleTail => total - 1,
            };
            eprintln!(
                "{}: adapter layers={}, side={}, device layers={}, side={}, test layers={total}, capacity={capacity}, frame {} -> {boundary}",
                world.resource::<RenderAdapterInfo>().name,
                adapter.max_texture_array_layers,
                adapter.max_texture_dimension_2d,
                limits.max_texture_array_layers,
                limits.max_texture_dimension_2d,
                boundary - 1
            );
            (animated_pack(total, boundary), capacity)
        });
        // A real south face supplies independent base UVs and local damage coordinates.
        scene.page_model(
            r#"{"solid":true,"render_layer":"cutout"}"#,
            r#"{"elements":[{"from":[0,0,0],"to":[16,16,16],
               "faces":{"south":{"texture":"block/strip","uv":[0,0,16,16]}}}]}"#,
        );
        scene.spawn_page_faces();
        scene
    }

    /// Align exact pixel boundaries for both the world quad and the tiled item mesh.
    fn spawn_page_faces(&mut self) {
        let world = self.app.world_mut();
        let layer = world
            .resource::<BlockTextures>()
            .table
            .get(&"block/strip".parse().expect("fixture id"))
            .expect("animated layer")
            .base_layer;
        for item in [false, true] {
            let mesh = tiled_rectangle(
                1.,
                1.,
                // One item texel per pixel exposes unscaled derivatives in a packed page.
                Vec2::new(if item { 8. } else { 1. }, 1.),
                PackedVertex::builder()
                    .layer(layer)
                    .item_light(item)
                    .light(light(0))
                    .paint(UNSHADED)
                    .build(),
            );
            let mesh = world.resource_mut::<Assets<Mesh>>().add(mesh);
            let transform =
                Transform::from_xyz(if item { 1.5 } else { 0.5 }, 0.5, 1.);
            if item {
                world.spawn((
                    Mesh3d(mesh),
                    ItemSurface(Layer::Cutout),
                    MeshTag::new(0),
                    transform,
                ));
            } else {
                let material =
                    world.resource::<VoxelMaterials>().cutout.clone();
                world.spawn((
                    Mesh3d(mesh),
                    MeshMaterial3d(material),
                    transform,
                ));
            }
        }
    }

    /// Draw the same baked face as the damage overlay, including its authored normal and paint.
    fn show_turf(&mut self, cell: IVec3, surface: TurfFace) {
        self.clear_fixture();
        let side = matches!(surface, TurfFace::Side);
        let item = matches!(surface, TurfFace::Item);
        self.page_model(
            if matches!(surface, TurfFace::SharedTexture) {
                r#"{"solid":true,"render_layer":"cutout","tints":[[255,255,255]]}"#
            } else {
                r#"{"solid":true,"render_layer":"cutout","biome_tint":"turf","tints":[[255,255,255]]}"#
            },
            if side {
                r#"{"elements":[{"from":[0,0,0],"to":[16,16,16],"shade":false,
                   "faces":{"south":{"texture":"block/turf","tintindex":0}}}]}"#
            } else if matches!(surface, TurfFace::HalfTop) {
                r#"{"elements":[{"from":[0,0,0],"to":[16,8,16],"shade":false,
                   "faces":{"up":{"texture":"block/turf","tintindex":0}}}]}"#
            } else {
                r#"{"elements":[{"from":[0,0,0],"to":[16,16,16],"shade":false,
                   "faces":{"up":{"texture":"block/turf","tintindex":0}}}]}"#
            },
        );
        let world = self.app.world_mut();
        let registry = &world.resource::<Blocks>().0;
        let state = registry.state_by_name("sample").expect("turf state");
        let mut mesh = MeshBuffers::builder()
            .indices(vec![0, 1, 2, 0, 2, 3])
            .build();
        registry.state(state).for_each_face_group(cell, |faces| {
            let face = faces.first().expect("one baked face");
            // Match the unshaded white and turf entries of the fixture's GPU paint palette.
            let paint = if registry.paint(face.paint).biome
                == Some(voxel_block::BiomeTint::Turf)
            {
                3
            } else {
                UNSHADED
            };
            for (position, uv) in face.corners.into_iter().zip(face.uvs) {
                mesh.push(
                    PackedVertex::builder()
                        .layer(face.texture.base_layer)
                        .face(PackedVertex::face_code(face.normal))
                        .position(position)
                        .uv(uv)
                        .light(light(0))
                        .paint(paint)
                        .item_light(item)
                        .build(),
                );
            }
        });
        let (normal, up) = if side {
            (Vec3::Z, Vec3::Y)
        } else {
            (Vec3::Y, Vec3::NEG_Z)
        };
        let center = cell.as_vec3() + 0.5 + 0.5 * normal;
        let camera = self.views.first().expect("one camera").1;
        world.entity_mut(camera).insert(
            Transform::from_translation(center + normal * 2.)
                .looking_at(center, up),
        );
        let mesh = world
            .resource_mut::<Assets<Mesh>>()
            .add(mesh.into_mesh(default()));
        let transform = Transform::from_translation(cell.as_vec3());
        if item {
            world.spawn((
                Mesh3d(mesh),
                ItemSurface(Layer::Cutout),
                MeshTag::new(0),
                transform,
            ));
        } else {
            let material = world.resource::<VoxelMaterials>().cutout.clone();
            world.spawn((Mesh3d(mesh), MeshMaterial3d(material), transform));
        }
    }

    /// Measure color, prepass depth and the crack overlay without advancing between readbacks.
    fn page_frame(
        &mut self,
        millis: u64,
        cell: IVec3,
        progress: f64,
    ) -> (Vec<Vec3>, Vec<bool>, Vec<Vec3>) {
        let world = self.app.world_mut();
        world.resource_mut::<MiningCracks>().0 = None;
        world
            .resource_mut::<Time<Virtual>>()
            .advance_to(Duration::from_millis(millis));
        let colors = self.page_colors();
        // The animated page test needs only the binary texture cutoff.
        let mask = PrepassDepth::values(&self.app)
            .into_iter()
            .map(|z| z > 0.)
            .collect();
        let world = self.app.world_mut();
        let state = world
            .resource::<Blocks>()
            .0
            .state_by_name("sample")
            .expect("sample state");
        world.resource_mut::<MiningCracks>().0 =
            Some(CrackTarget::new(cell, state, progress));
        (colors, mask, self.page_colors())
    }

    /// Read an entire frame in display RGB, retaining the exact pixel coordinates.
    fn page_colors(&mut self) -> Vec<Vec3> {
        let mut pixels = Vec::new();
        self.readback("paged materials", |_, image| {
            for y in 0..SIZE {
                for x in 0..SIZE {
                    pixels.push(
                        image
                            .get_color_at(x, y)
                            .expect("color pixel")
                            .to_srgba()
                            .to_vec3(),
                    );
                }
            }
        });
        pixels
    }
}

/// Every layout must switch color, prepass coverage, item texels and both crack lookups together.
#[test]
#[ignore = "requires a graphics adapter for color and depth readback"]
fn paged_frames_match_single_array() {
    let mut reference = Vec::new();
    for (layout, limit) in [
        (Layout::Single, None),
        (Layout::Split, None),
        (Layout::Grid, None),
        (Layout::SingleTail, None),
        (Layout::Single, Some(256)),
        (Layout::Split, Some(256)),
    ] {
        // Each device profile gets its own unsplit reference with identical logical frames.
        if matches!(layout, Layout::Single) {
            reference.clear();
        }
        let mut scene = Scene::animated_pages(layout, limit);
        for frame in 0..2 {
            // Force stage and base to come from opposite pages in the two-page run.
            let stage = if frame == 0 { 0.95 } else { 0. };
            let (colors, mask, cracked) =
                scene.page_frame(frame as u64 * 150, IVec3::ZERO, stage);
            let damaged = colors
                .iter()
                .zip(&cracked)
                .filter(|(a, b)| a.distance(**b) > 0.1)
                .count();
            let count = mask.iter().filter(|&&covered| covered).count();
            let center = 32 * SIZE as usize;
            eprintln!(
                "layout={layout:?}, frame={frame}, world={:?}, item={:?}, depth={count}, damaged={damaged}",
                [4, 12, 20, 28].map(|x| colors[center + x]),
                [40, 41, 56, 57].map(|x| colors[center + x])
            );
            let expected = if frame == 0 { Vec3::X } else { Vec3::Y };
            for (i, &rgb) in colors.iter().enumerate() {
                let (x, y) = (i % 64, i / 64);
                let half = if x < 32 { x / 8 % 2 } else { x % 2 };
                let covered = (16..48).contains(&y) && half == frame;
                assert_eq!(
                    mask[i], covered,
                    "prepass pixel {x},{y}, frame {frame}"
                );
                let color = if covered { expected } else { Vec3::ZERO };
                assert!(
                    rgb.abs_diff_eq(color, 0.05),
                    "pixel {x},{y}: {rgb} vs {color}"
                );
                // The two damage stages darken opposite halves, never the held item.
                assert_eq!(
                    rgb.distance(cracked[i]) > 0.1,
                    covered && x < 32 && ((y < 32) == (frame == 1)),
                    "crack pixel {x},{y}, frame {frame}"
                );
            }
            assert_eq!(damaged, 256);
            if matches!(layout, Layout::Single) {
                reference.push((colors, mask, cracked));
            } else {
                assert!(
                    (colors, mask, cracked) == reference[frame],
                    "layout {layout:?} differs from the single-array capture on frame {frame}"
                );
            }
        }
    }
}

/// The world-selected turf variant must supply alpha to both depth and cracks across a page.
#[test]
#[ignore = "requires a graphics adapter for color and depth readback"]
fn paged_turf_variant_matches_depth_and_cracks() {
    let cell = IVec3::new(5, 0, 0);
    let mut scene = Scene::paged_cutout(Some(256), |world| {
        let limits = world.resource::<RenderDevice>().limits();
        assert_eq!(limits.max_texture_array_layers, 256);
        (turf_pack(), limits.max_texture_array_layers)
    });
    let layers = scene.app.world().resource::<BlockTextures>().turf_layers();
    assert_eq!(layers, UVec4::new(253, 255, 253, 1));
    scene.show_turf(cell, TurfFace::Top);
    for (millis, expected) in [(0, Vec3::X), (150, Vec3::Y)] {
        let (colors, mask, cracked) = scene.page_frame(millis, cell, 0.95);
        let visible = colors
            .iter()
            .filter(|c| c.abs_diff_eq(expected, 0.05))
            .count();
        let depth = mask.iter().filter(|&&hit| hit).count();
        let damaged = colors
            .iter()
            .zip(&cracked)
            .filter(|(a, b)| a.distance(**b) > 0.1)
            .count();
        eprintln!(
            "turf {cell} at {millis} ms, stage 9, center={:?}, visible={visible}, depth={depth}, damaged={damaged}",
            colors[32 * 64 + 32]
        );
        assert_eq!((visible, depth, damaged), (1024, 1024, 1024));
        for (i, rgb) in colors.iter().enumerate() {
            let inside =
                (16..48).contains(&(i % 64)) && (16..48).contains(&(i / 64));
            assert!(
                rgb.abs_diff_eq(
                    if inside { expected } else { Vec3::ZERO },
                    0.05
                ),
                "color pixel {i}"
            );
            assert_eq!(mask[i], inside, "depth pixel {i}");
            assert_eq!(
                rgb.distance(cracked[i]) > 0.1,
                inside,
                "crack pixel {i}"
            );
        }
    }

    // Keep the same hash under the top and the upper half of the south face. Each control
    // must first cover the camera, then disappear on the transparent plain frame.
    for (start, surface, at) in [
        (200, TurfFace::SharedTexture, cell),
        (400, TurfFace::Side, cell - IVec3::Z),
        (600, TurfFace::Item, cell),
        // The overlay's depth offset must not move a half-height top across the Y rounding tie.
        (800, TurfFace::HalfTop, cell),
    ] {
        scene.show_turf(at, surface);
        // Items have no world damage target. The fixture's empty stage 0 leaves them untouched.
        let progress = if matches!(surface, TurfFace::Item) {
            0.
        } else {
            0.95
        };
        let (_, first, _) = scene.page_frame(start, at, progress);
        assert_eq!(
            first.iter().filter(|&&hit| hit).count(),
            1024,
            "{surface:?}"
        );
        let (colors, mask, cracked) =
            scene.page_frame(start + 150, at, progress);
        assert!(!mask.iter().any(|&hit| hit), "{surface:?} retained depth");
        assert!(
            colors.iter().all(|&pixel| pixel == Vec3::ZERO),
            "{surface:?} retained color"
        );
        assert!(colors == cracked, "{surface:?} retained cracks");
        eprintln!(
            "turf control {surface:?}: plain depth 1024 -> 0, no residual color or cracks"
        );
    }
}
