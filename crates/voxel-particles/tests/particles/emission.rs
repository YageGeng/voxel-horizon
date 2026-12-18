//! Emission regressions that exercise stalled uploads and intermittent GPU bursts.
use std::time::Duration;

use bevy::camera::visibility::RenderLayers;
use bevy::mesh::MeshTag;
use bevy::prelude::*;
use bevy::render::render_asset::RenderAssetBytesPerFrame;
use bevy::render::settings::WgpuFeatures;
use bevy_hanabi::{EffectMesh, ParticleEffect};
use voxel_assets::{BlockTextures, TexturePages};
use voxel_block::{AnimationMeta, Layer};
use voxel_particles::{Debris, MiningDebris};
use voxel_render::{ItemSurface, VoxelMaterials};
use voxel_world::StreamingConfig;

use super::{FRAME, Scene};

/// A paused upload cannot consume a one-shot before its mesh and textures reach the GPU.
#[test]
#[ignore = "requires a graphics adapter with compute and render readback"]
fn first_burst_waits_for_upload_and_reuses_its_gpu_instance() {
    let mut scene = Scene::new(true);
    scene
        .app
        .world_mut()
        .resource_mut::<StreamingConfig>()
        .max_in_flight = 4;
    let point = Vec3::new(16.5, 16.56, 16.5);
    scene.look(point.truncate(), 0.45);
    let event = MiningDebris::Chips {
        state: scene.state("stone"),
        point,
        away: Vec3::Y,
    };
    scene.app.insert_resource(RenderAssetBytesPerFrame::new(0));
    scene.emit(event);
    // Hold the request longer than the longest flake lifetime. Its GPU clock has not started.
    scene.frames(36, FRAME);
    let world = scene.app.world_mut();
    let first = world
        .query_filtered::<Entity, With<Debris>>()
        .single(world)
        .expect("the pending action");
    assert!(
        world.get::<ParticleEffect>(first).is_none(),
        "an unuploaded action reached the native spawner"
    );
    scene
        .app
        .insert_resource(RenderAssetBytesPerFrame::default());
    scene.wait_image("the original action after uploads resume", |s| {
        !s.pixels.is_empty()
    });
    let seed = scene
        .app
        .world()
        .get::<ParticleEffect>(first)
        .and_then(|effect| effect.prng_seed)
        .expect("a distinct per-action seed");
    let first_mesh = scene
        .app
        .world()
        .get::<EffectMesh>(first)
        .expect("first particle mesh")
        .0
        .id();
    scene.frames(40, FRAME);
    assert!(scene.capture().pixels.is_empty());
    assert_eq!(scene.emitters(), 0);
    assert!(
        scene.app.world().get::<ParticleEffect>(first).is_some(),
        "the idle interval should reuse the GPU slab"
    );

    scene.look(point.truncate(), 1.0);
    for (offset, material) in [(-0.2, "stone_slab"), (0.2, "stone")] {
        scene.emit(MiningDebris::Chips {
            state: scene.state(material),
            point: point + Vec3::X * offset,
            away: Vec3::Y,
        });
    }
    scene.wait_image("two distinct uploads after idle", |s| {
        s.pixels.iter().any(|(p, _)| p.x < point.x - 0.1)
            && s.pixels.iter().any(|(p, _)| p.x > point.x + 0.1)
    });
    let world = scene.app.world_mut();
    let seeds = world
        .query_filtered::<&ParticleEffect, With<Debris>>()
        .iter(world)
        .map(|effect| effect.prng_seed.expect("a per-action seed"))
        .collect::<std::collections::HashSet<_>>();
    assert_eq!(
        seeds.len(),
        2,
        "concurrent actions must not repeat their scatter"
    );
    assert!(
        !seeds.contains(&seed),
        "a reused emitter inherited its old action's seed"
    );
    assert!(
        world.get::<Debris>(first).is_some(),
        "the first emitter should be reused"
    );
    assert_ne!(
        world
            .get::<EffectMesh>(first)
            .expect("the reused flake's mesh")
            .0
            .id(),
        first_mesh,
        "the reused instance must bind the newly struck model"
    );
    scene.frames(40, FRAME);
    assert_eq!(scene.emitters(), 0);
    let world = scene.app.world_mut();
    assert_eq!(
        world.query::<&ParticleEffect>().iter(world).count(),
        1,
        "only one empty instance of an effect is needed"
    );
    // Only the idle timeout remains, so advance the fixed clock without rendering 180 quiet frames.
    scene.frames(16, std::time::Duration::from_millis(240));
    let world = scene.app.world_mut();
    assert_eq!(
        world.query::<&ParticleEffect>().iter(world).count(),
        0,
        "an unused GPU allocation must retire"
    );
}

impl Scene {
    /// Bake a red/green pair across the page boundary for both short and non-hourly cycles.
    fn paged_debris(frametime: u32) -> Self {
        use bevy::asset::RenderAssetUsages;
        use bevy::image::ImageSampler;
        use bevy::render::{
            render_resource::{Extent3d, TextureDimension, TextureFormat},
            renderer::{RenderAdapter, RenderDevice},
            storage::ShaderBuffer,
        };
        use voxel_core::GameState;

        let mut scene = Self::new(true);
        // Re-enter so the production particle surface table is baked with the test animation.
        scene
            .app
            .world_mut()
            .resource_mut::<NextState<GameState>>()
            .set(GameState::Title);
        scene.frames(4, super::HOLD);
        let world = scene.app.world_mut();
        let pack = world.resource::<BlockTextures>();
        let base = pack
            .table
            .get(&"block/stone".parse().expect("stone texture id"))
            .expect("stock stone")
            .base_layer;
        let capacity = u32::from(base) + 1;
        let edge = pack.opaque.edge();
        let mut animations = pack.layer_animations.clone();
        // Use the actual pack's stone surface and the same tick conversion as the texture baker.
        let animation = AnimationMeta {
            frametime,
            other: default(),
        };
        animations
            .get_mut(usize::from(base)..=usize::from(base) + 1)
            .expect("two stone frames")
            .fill([2, animation.frame_ms()]);
        let mut image = Image::new_fill(
            Extent3d {
                width: edge,
                height: edge,
                depth_or_array_layers: animations.len() as u32,
            },
            TextureDimension::D2,
            &[0, 0, 255, 255],
            TextureFormat::Rgba8UnormSrgb,
            RenderAssetUsages::RENDER_WORLD,
        );
        image.sampler = ImageSampler::nearest();
        let layers = image
            .data
            .as_mut()
            .expect("RGBA data")
            .as_chunks_mut::<4>()
            .0;
        let stride = (edge * edge) as usize;
        let start = usize::from(base) * stride;
        let (red, green) = layers
            .get_mut(start..start + stride * 2)
            .expect("two adjacent layers")
            .split_at_mut(stride);
        red.fill([255, 0, 0, 255]);
        green.fill([0, 255, 0, 255]);
        let device = world.resource::<RenderDevice>();
        assert!(
            !device
                .features()
                .contains(WgpuFeatures::TEXTURE_BINDING_ARRAY)
        );
        let limits = device.limits();
        let adapter = world.resource::<RenderAdapter>().limits();
        assert!(capacity <= limits.max_texture_array_layers);
        let pages = TexturePages::split(
            image,
            capacity,
            limits.max_texture_dimension_2d,
        )
        .expect("two pages fit the device");
        eprintln!(
            "debris: adapter layers={}, side={}, device layers={}, side={}, total={}, capacity={capacity}, {} ms, stone {base} -> {capacity}",
            adapter.max_texture_array_layers,
            adapter.max_texture_dimension_2d,
            limits.max_texture_array_layers,
            limits.max_texture_dimension_2d,
            animations.len(),
            animation.frame_ms()
        );
        let mut images = world.resource_mut::<Assets<Image>>();
        let first = images.add(pages.first);
        let extra = images.add(pages.rest.expect("second stone frame"));
        let table = world.resource_mut::<Assets<ShaderBuffer>>().add(
            ShaderBuffer::new(
                animations.clone(),
                RenderAssetUsages::RENDER_WORLD,
            ),
        );
        let mut pack = world.resource_mut::<BlockTextures>();
        pack.array = first;
        pack.extra_array = Some(extra);
        pack.animations = table;
        pack.layer_animations = animations;
        world.resource_mut::<StreamingConfig>().max_in_flight = 4;
        scene.enter();
        scene.look(Vec2::new(16.5, 22.5), 2.5);
        scene
    }

    /// Place unshaded world and item quads on either side of the burst for a single GPU readback.
    fn show_frame_references(&mut self, base: u16) {
        let world = self.app.world_mut();
        let panels = [false, true].map(|item| {
            let mesh = Mesh::from(Rectangle::new(0.25, 0.25))
                .with_inserted_attribute(
                    Mesh::ATTRIBUTE_UV_1,
                    vec![[f32::from(base), if item { 0. } else { 1. }]; 4],
                )
                .with_inserted_attribute(
                    Mesh::ATTRIBUTE_COLOR,
                    vec![[1.0_f32, 1., 1., 0.]; 4],
                );
            let handle = world.resource_mut::<Assets<Mesh>>().add(mesh);
            let transform =
                Transform::from_xyz(if item { 17.5 } else { 15.5 }, 22.5, 16.);
            if item {
                world
                    .spawn((
                        Mesh3d(handle),
                        ItemSurface(Layer::Opaque),
                        MeshTag::new(0),
                        transform,
                    ))
                    .id()
            } else {
                let material = world.resource::<VoxelMaterials>().solid.clone();
                world
                    .spawn((
                        Mesh3d(handle),
                        MeshMaterial3d(material),
                        transform,
                    ))
                    .id()
            }
        });
        // Scene hides newly added terrain. Reveal only the two reference quads after that pass.
        self.frames(1, super::HOLD);
        let world = self.app.world_mut();
        for panel in panels {
            world.entity_mut(panel).remove::<RenderLayers>();
        }
    }
}

/// The same live burst must change hue when its vertex-selected frame moves to another page.
#[test]
#[ignore = "requires a graphics adapter with compute and render readback"]
fn paged_debris_frame() {
    let mut scene = Scene::paged_debris(2);
    scene.emit(MiningDebris::Break {
        state: scene.state("stone"),
        cell: IVec3::new(16, 22, 16),
    });
    for (frame, expected) in [Vec3::X, Vec3::Y].into_iter().enumerate() {
        if frame == 1 {
            scene.frames(1, Duration::from_millis(150));
        }
        let sample = scene
            .wait_image("animated debris", |sample| sample.pixels.len() > 100);
        let count = sample.pixels.len();
        let mean = sample.pixels.iter().map(|(_, rgb)| *rgb).sum::<Vec3>()
            / count as f32;
        eprintln!(
            "debris frame {frame}: {count} GPU pixels, mean sRGB {mean:?}"
        );
        assert!(
            mean.dot(expected) > 0.1 && mean.cross(expected).length() < 0.03,
            "{mean}"
        );
    }
}

/// A 700 ms loop drifts by one frame at the hour if debris uses cumulative simulation time.
#[test]
#[ignore = "requires a graphics adapter with compute and render readback"]
fn paged_debris_matches_world_after_clock_wrap() {
    let mut scene = Scene::paged_debris(7);
    let pack = scene.app.world().resource::<BlockTextures>();
    let base = pack
        .table
        .get(&"block/stone".parse().expect("stone texture id"))
        .expect("stock stone")
        .base_layer;
    assert_eq!((pack.layer_animations.len(), base), (400, 243));
    assert_eq!(pack.layer_animations[243], [2, 350]);

    scene.show_frame_references(base);
    // Advance the material clock before emission and again on the same live burst. The
    // microsecond capture steps keep the reference quads spatially separate from the debris.
    for (millis, expected) in [(50, Vec3::X), (400, Vec3::Y)] {
        scene
            .app
            .world_mut()
            .resource_mut::<Time<Virtual>>()
            .advance_to(Duration::from_millis(3_600_000 + millis));
        if millis == 50 {
            scene.emit(MiningDebris::Break {
                state: scene.state("stone"),
                cell: IVec3::new(16, 22, 16),
            });
        }
        let sample = scene.wait_image("debris after the hour", |image| {
            image
                .pixels
                .iter()
                .filter(|(p, _)| (p.x - 16.5).abs() < 0.75)
                .count()
                > 100
        });
        let time = scene.app.world().resource::<Time>();
        assert_eq!(time.elapsed_wrapped().as_millis(), u128::from(millis));
        let mut counts = [0_usize; 3];
        let mut sums = [Vec3::ZERO; 3];
        for (p, rgb) in sample.pixels {
            let region = if p.x < 15.75 {
                0
            } else if p.x > 17.25 {
                1
            } else {
                2
            };
            counts[region] += 1;
            sums[region] += rgb;
        }
        let means =
            std::array::from_fn::<_, 3, _>(|i| sums[i] / counts[i] as f32);
        eprintln!(
            "virtual={:?}, wrapped={:?}, world/item/debris pixels={counts:?}, mean sRGB={means:?}",
            time.elapsed(),
            time.elapsed_wrapped()
        );
        assert!(counts.iter().all(|&n| n > 100));
        for (name, rgb) in ["world", "item", "debris"].into_iter().zip(means) {
            assert!(
                rgb.dot(expected) > 0.1 && rgb.cross(expected).length() < 0.03,
                "{name} at {millis} ms after wrap: expected {expected}, got {rgb}"
            );
        }
    }
}

/// A frozen glass burst must disappear behind a nearby opaque wall in both sample modes.
#[test]
#[ignore = "requires a graphics adapter for Hanabi and handover readback"]
fn horizon_glass_particles_stay_behind_opaque_voxels() {
    let mut scene = Scene::new(true);
    scene.background(Color::BLACK);
    let world = scene.app.world_mut();
    world.resource_mut::<StreamingConfig>().max_in_flight = 4;
    let camera = world
        .query_filtered::<Entity, With<Camera3d>>()
        .single(world)
        .unwrap();
    // A narrow perspective keeps the miner's burst large despite its 162-block distance.
    world.entity_mut(camera).insert((
        Transform::from_xyz(16.5, 22.5, 178.5),
        Projection::Perspective(PerspectiveProjection {
            fov: 0.014,
            ..default()
        }),
        bevy::core_pipeline::prepass::DepthPrepass,
    ));
    let stone = world
        .resource::<BlockTextures>()
        .table
        .get(&"block/stone".parse().expect("stone texture id"))
        .unwrap()
        .base_layer;
    let panel = Mesh::from(Rectangle::new(1.8, 1.8))
        .with_inserted_attribute(
            Mesh::ATTRIBUTE_UV_1,
            vec![[f32::from(stone), 1.]; 4],
        )
        .with_inserted_attribute(
            Mesh::ATTRIBUTE_COLOR,
            vec![[0., 0., 0., 0.]; 4],
        );
    let mesh = world.resource_mut::<Assets<Mesh>>().add(panel);
    let material = world.resource::<VoxelMaterials>().cutout.clone();
    let wall = world
        .spawn((
            Mesh3d(mesh),
            MeshMaterial3d(material),
            MeshTag::new(0x8001_0006),
            Transform::from_xyz(16.5, 22.5, 35.),
            Visibility::Hidden,
        ))
        .id();
    scene.emit(MiningDebris::Break {
        state: scene.state("glass"),
        cell: IVec3::new(16, 22, 16),
    });
    scene.wait_image("distant glass chips", |image| image.pixels.len() > 200);
    scene
        .app
        .world_mut()
        .entity_mut(wall)
        .remove::<RenderLayers>();
    // Integrate the same stationary fragments with and without the wall. This also
    // checks multiple translucent faces along one ray, independently of their order.
    let mut ratios = Vec::new();
    for msaa in [Msaa::Off, Msaa::Sample4] {
        scene.app.world_mut().entity_mut(camera).insert(msaa);
        let mut energy = [0.; 2];
        for (value, visibility) in energy
            .iter_mut()
            .zip([Visibility::Hidden, Visibility::Inherited])
        {
            scene.app.world_mut().entity_mut(wall).insert(visibility);
            scene.frames(6, super::HOLD);
            let image = scene.capture();
            image.save(&format!("horizon-glass-{msaa:?}-{visibility:?}"));
            for (_, rgb) in image.pixels {
                let color = LinearRgba::from(Srgba::rgb(rgb.x, rgb.y, rgb.z));
                *value += color.red + color.green + color.blue;
            }
        }
        let ratio = energy[1] / energy[0];
        eprintln!("horizon glass particles {msaa:?}: {energy:?} ratio={ratio}");
        ratios.push(ratio);
    }
    // A fully hidden burst contributes no light, even through multisampled glass.
    for ratio in ratios {
        assert!(ratio < 0.001, "particles leaked through the wall: {ratio}");
    }
}
