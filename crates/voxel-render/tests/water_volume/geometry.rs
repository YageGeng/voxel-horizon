//! GPU checks for voxel vertex layouts, tiled face edges and the normal prepass.

use super::*;
use voxel_assets::TextureArrayBuilder;
use voxel_render::IntoEditableMesh;

/// The closest opaque surface must win in either index order, even at the distance cut.
#[test]
#[ignore = "requires a graphics adapter for horizon coverage readback"]
fn horizon_cut_preserves_opaque_depth_in_both_triangle_orders() {
    use bevy::core_pipeline::prepass::{DepthPrepass, MotionVectorPrepass};
    use bevy::mesh::MeshTag;

    let mut scene = Scene::new(&[View::Dry], UVec2::splat(View::SIZE));
    scene.clear_fixture();
    let world = scene.app.world_mut();
    let camera = scene.views[0].1;
    let eye = Vec3::new(16., 0., 16.);
    world.entity_mut(camera).insert((
        Transform::from_translation(eye),
        Projection::Perspective(PerspectiveProjection {
            fov: 0.04,
            ..default()
        }),
        DepthPrepass,
        MotionVectorPrepass,
    ));
    // A blue background exposes any depth left behind by a clipped surface.
    let background = world.resource_mut::<Assets<StandardMaterial>>().add(
        StandardMaterial {
            base_color: Color::linear_rgb(0., 0., 1.),
            unlit: true,
            ..default()
        },
    );
    let back = world
        .resource_mut::<Assets<Mesh>>()
        .add(Rectangle::new(12., 12.));
    world.spawn((
        Mesh3d(back),
        MeshMaterial3d(background),
        Transform::from_translation(eye - Vec3::Z * 200.),
    ));
    // One draw contains a transparent texel, the red surface and an occluded
    // white wall. The depth test must select red before any color is blended.
    let material = world.resource::<VoxelMaterials>().cutout.clone();
    // A multisampled camera needs an independent winner for each covered sample.
    for msaa in [Msaa::Off, Msaa::Sample4] {
        scene.app.world_mut().entity_mut(camera).insert(msaa);
        let mut orders = Vec::new();
        for rear_first in [false, true] {
            let mut buffers = MeshBuffers::builder().build();
            for (layer, z) in [(CLEAR, 4.), (0, 2.), (PLAIN, 0.)] {
                for (x, y) in [(10., 10.), (0., 10.), (0., 0.), (10., 0.)] {
                    buffers.push(
                        PackedVertex::builder()
                            .layer(layer)
                            .paint(UNSHADED)
                            .light(light(0))
                            .face(PackedVertex::face_code(Vec3::Z))
                            .position(Vec3::new(x, y, z))
                            .uv(Vec2::new(x, y) * 0.1)
                            .build(),
                    );
                }
            }
            for base in if rear_first { [8, 4, 0] } else { [0, 4, 8] } {
                buffers.indices.extend([0, 1, 2, 0, 2, 3].map(|i| i + base));
            }
            let world = scene.app.world_mut();
            let mesh = world
                .resource_mut::<Assets<Mesh>>()
                .add(buffers.into_mesh(RenderAssetUsages::all()));
            let face = world
                .spawn((
                    Mesh3d(mesh),
                    MeshMaterial3d(material.clone()),
                    MeshTag::new(0x8001_0006),
                ))
                .id();
            let mut frames = Vec::new();
            // At radius six the 144-block cut crosses first the white
            // wall and then the red one. Clear texels never write depth.
            for distance in [140., 143.9, 144.1, 164.] {
                scene.app.world_mut().entity_mut(face).insert(
                    Transform::from_translation(
                        eye - Vec3::new(5., 5., distance + 2.),
                    ),
                );
                scene.readback("horizon cut", |_, image| {
                    let expected =
                        if distance < 144. { Vec3::X } else { Vec3::Z };
                    frames.push((image.clone(), expected));
                });
            }
            orders.push(frames);
            scene.app.world_mut().despawn(face);
        }
        for ((image, expected), (other, _)) in orders[0].iter().zip(&orders[1])
        {
            assert!(
                image.data == other.data,
                "{msaa:?} triangle order changed visibility"
            );
            for y in 8..56 {
                let color = image
                    .get_color_at(View::CENTER, y)
                    .unwrap()
                    .to_linear()
                    .to_vec3();
                assert!(
                    color.abs_diff_eq(*expected, 0.02),
                    "{msaa:?} {y}: {color} expected {expected}"
                );
            }
        }
    }
}

/// A 1440p view must not need a screen-sized storage binding for walls and glass.
#[test]
#[ignore = "requires a graphics adapter for a multisampled 1440p target"]
fn horizon_msaa_works_with_a_128_mib_storage_limit() {
    use bevy::core_pipeline::prepass::DepthPrepass;
    use bevy::mesh::MeshTag;
    use bevy::render::settings::WgpuLimits;

    let mut scene = Scene::with_array(
        &[View::Dry],
        UVec2::new(2560, 1440),
        WgpuSettings {
            constrained_limits: Some(WgpuLimits {
                max_storage_buffer_binding_size: 128 * 1024 * 1024,
                ..WgpuLimits::unlimited()
            }),
            ..default()
        },
        |_| (Scene::fixture_array(), u32::MAX),
    );
    scene.clear_fixture();
    let camera = scene.views[0].1;
    let world = scene.app.world_mut();
    world.entity_mut(camera).insert((
        Msaa::Sample4,
        DepthPrepass,
        bevy::camera::Hdr,
    ));
    let materials = world.resource::<VoxelMaterials>();
    let wall = materials.cutout.clone();
    let glass = materials.translucent.clone();
    for (layer, material, z) in [(0, wall, -139.), (1, glass, -147.)] {
        let vertex = PackedVertex::builder()
            .layer(layer)
            .paint(UNSHADED)
            .light(light(0))
            .build();
        let mesh = world
            .resource_mut::<Assets<Mesh>>()
            .add(packed_rectangle(16., 16., vertex));
        let mut face = world.spawn((
            Mesh3d(mesh),
            MeshMaterial3d(material),
            Transform::from_xyz(0., 0., z),
        ));
        if layer == 0 {
            face.insert(MeshTag::new(0x8001_0006));
        }
    }
    // Disabling a camera drops its attachments. A fresh view must select the same opaque face.
    let red = scene.pixel("limited multisampled view", 1280, 720);
    assert!(red.abs_diff_eq(Vec3::X, 0.01), "{red}");
    scene
        .app
        .world_mut()
        .get_mut::<Camera>(camera)
        .unwrap()
        .is_active = false;
    scene.app.update();
    scene
        .app
        .world_mut()
        .get_mut::<Camera>(camera)
        .unwrap()
        .is_active = true;
    assert_eq!(scene.pixel("reactivated view", 1280, 720), red);
}

/// A leaf either keeps its actual reverse-Z depth or leaves the atmosphere unobstructed.
#[test]
#[ignore = "requires a graphics adapter for atmospheric color and depth readback"]
fn horizon_cut_keeps_sky_depth_clear_behind_foliage() {
    use super::pages::{PrepassDepth, SIZE};
    use bevy::core_pipeline::prepass::{DepthPrepass, MotionVectorPrepass};
    use bevy::mesh::MeshTag;

    let mut scene = Scene::new(&[View::Dry], UVec2::splat(SIZE));
    scene.clear_fixture();
    scene.aim_sun(Vec3::NEG_Y, Vec3::NEG_Z);
    PrepassDepth::install(&mut scene.app);
    let world = scene.app.world_mut();
    let camera = scene.views[0].1;
    let eye = Vec3::new(16., 320., 16.);
    let pitch = 0.20_f32;
    world.entity_mut(camera).insert((
        Transform::from_translation(eye)
            .with_rotation(Quat::from_rotation_x(pitch)),
        Projection::Perspective(PerspectiveProjection {
            fov: 0.04,
            near: 0.1,
            ..default()
        }),
        CameraEnvironment::sky_bundle(),
        Tonemapping::AcesFitted,
        DepthPrepass,
        MotionVectorPrepass,
    ));
    // Layer zero passes the leaf cutoff but has a red pigment absent from the sky.
    let mesh = world.resource_mut::<Assets<Mesh>>().add(packed_rectangle(
        10.,
        10.,
        PackedVertex::builder()
            .layer(0)
            .paint(UNSHADED)
            .light(light(0))
            .build(),
    ));
    let material = world.resource::<VoxelMaterials>().cutout.clone();
    let face = world
        .spawn((
            Mesh3d(mesh),
            MeshMaterial3d(material),
            MeshTag::new(0x8000_0006),
        ))
        .id();
    // Straddle the cut and repeat on the opposite side to catch stale depth.
    for temporal in [false, true] {
        if temporal {
            scene.app.world_mut().entity_mut(camera).insert((
                bevy::anti_alias::taa::TemporalAntiAliasing::default(),
                bevy::core_pipeline::prepass::NoBackgroundMotionVectors,
            ));
        }
        let center = SIZE / 2;
        for distance in [142., 143.9, 144.1, 175.3, 143.9] {
            scene.app.world_mut().entity_mut(face).insert(
                Transform::from_translation(
                    eye + Vec3::new(0., distance * pitch.tan(), -distance),
                ),
            );
            // Allow the atmosphere and TAA history to converge on this pose.
            for _ in 0..40 {
                scene.app.update();
            }
            let color = scene.pixel("leaf against sky", center, center);
            let depths = PrepassDepth::values(&scene.app);
            let z = depths[(center * SIZE + center) as usize];
            if distance < 144. {
                let expected = 0.1 * pitch.cos() / distance;
                assert!(
                    (z / expected - 1.).abs() < 0.002,
                    "{distance} depth={z}"
                );
                assert!(color.x - color.z > 0.45, "missing leaf {color}");
            } else {
                assert!(z.abs() < 1e-8, "retired leaf wrote depth {z}");
                assert!(color.z > 0.7 && color.y > 0.55, "dark sky {color}");
            }
        }
    }
}

impl Scene {
    /// Builds two adjoining faces with the production mip chain and sampler.
    fn tiled_wall() -> Self {
        let views = [Msaa::Off, Msaa::Sample4]
            .map(|msaa| View::Orthographic(msaa, 0.1));
        let mut scene = Self::new(&views, UVec2::splat(View::SIZE));
        scene.submerge(false);
        let world = scene.app.world_mut();

        // Use the production sampler and mip chain. Red dirt and green grass make leakage measurable.
        let mut tile = Image::new_fill(
            Extent3d {
                width: 64,
                height: 64,
                depth_or_array_layers: 1,
            },
            TextureDimension::D2,
            &[255, 0, 0, 255],
            TextureFormat::Rgba8UnormSrgb,
            RenderAssetUsages::all(),
        );
        let mut textures = TextureArrayBuilder::default();
        let dirt = "block/dirt".parse().expect("valid dirt texture ID");
        let grass = "block/grass".parse().expect("valid grass texture ID");
        textures.push(&dirt, &tile, None).expect("red dirt layer");
        let data = tile.data.as_mut().expect("CPU texture pixels");
        let (pixels, _) = data.as_chunks_mut::<4>();
        pixels
            .get_mut(..64 * 32)
            .expect("top half of the tile")
            .fill([0, 255, 0, 255]);
        textures
            .push(&grass, &tile, None)
            .expect("grass side layer");
        let array = world.resource::<BlockTextures>().array.id();
        world
            .resource_mut::<Assets<Image>>()
            .insert(array, textures.finish().image)
            .expect("replace the fixture texture array");

        let material = world.resource::<VoxelMaterials>().solid.clone();
        let height = 0.375;
        for (layer, y) in [(0, -height / 2.), (1, height / 2.)] {
            let mesh = tiled_rectangle(
                0.75,
                height,
                Vec2::new(1., 2.),
                PackedVertex::builder()
                    .layer(layer)
                    .light(light(0))
                    .paint(UNSHADED)
                    .build(),
            );
            let mesh = world.resource_mut::<Assets<Mesh>>().add(mesh);
            world.spawn((
                Mesh3d(mesh),
                MeshMaterial3d(material.clone()),
                Transform::from_xyz(0., y, -0.5),
            ));
        }
        scene
    }
}

/// A merged face repeats inside the quad but must not wrap across its outer edge.
#[test]
#[ignore = "requires a GPU adapter for offscreen readback"]
fn tiled_edges_keep_their_own_texels() {
    let mut scene = Scene::tiled_wall();
    // A slope exercises partial MSAA coverage. An exact half turn puts the
    // inclusive raster edge at V=2 without a rounding error from sin(pi).
    let half_turn = Quat::from_xyzw(0., 0., 1., 0.);
    for (stage, rotation, direction) in [
        ("aligned", Quat::IDENTITY, -1),
        ("tilted", Quat::from_rotation_z(0.02), -1),
        ("inverted", half_turn, 1),
        ("inverted tilt", half_turn * Quat::from_rotation_z(0.02), 1),
    ] {
        for (_, camera, _) in &scene.views {
            scene
                .app
                .world_mut()
                .get_mut::<Transform>(*camera)
                .unwrap()
                .rotation = rotation;
        }
        scene.readback(stage, |view, image| {
            let c = View::CENTER;
            let pixel =
                |x, y| image.get_color_at(x, y).unwrap().to_linear().to_vec3();
            // Both repeats must contain dirt followed by grass, even with UVs past one.
            let (dirt, grass) = (Vec3::X, Vec3::Y);
            for (offset, expected) in
                [(3, dirt), (9, grass), (15, dirt), (21, grass)]
            {
                let color = pixel(c, c.wrapping_add_signed(direction * offset));
                assert!(
                    color.abs_diff_eq(expected, 0.02),
                    "{stage} {view:?} at offset {offset}: {color:?}"
                );
            }
            for x in c - 16..=c + 16 {
                let color = pixel(x, c);
                assert!(
                    color.abs_diff_eq(dirt, 0.02),
                    "{stage} {view:?} at {x}: {color:?}"
                );
            }
        });
    }
}

/// Editable streams must retain the caller's vertex tint, light and shade switch on upload.
#[test]
#[ignore = "requires a GPU adapter for offscreen readback"]
fn editable_attributes_reach_the_voxel_material() {
    let mut scene = Scene::new(&[View::Dry], UVec2::splat(View::SIZE));
    let world = scene.app.world_mut();
    let mut quad = MeshBuffers::builder()
        .indices(vec![0, 1, 2, 0, 2, 3])
        .build();
    for (x, y) in [(-0.3, -0.3), (0.3, -0.3), (0.3, 0.3), (-0.3, 0.3)] {
        quad.push(
            PackedVertex::builder()
                .position(Vec3::new(x, y, 0.))
                .face(PackedVertex::face_code(Vec3::Z))
                .light(3)
                .build(),
        );
    }
    let mut mesh = quad
        .into_editable_mesh(&[voxel_block::Paint::default()])
        .unwrap();
    let Some(bevy::mesh::VertexAttributeValues::Unorm8x4(colors)) =
        mesh.attribute_mut(Mesh::ATTRIBUTE_COLOR)
    else {
        panic!("expected editable vertex colors");
    };
    colors.fill(
        voxel_block::Paint {
            tint: [128, 255, 255],
            shade: false,
            biome: None,
        }
        .vertex(),
    );
    let material = world.resource::<VoxelMaterials>().solid.clone();
    let mesh = world.resource_mut::<Assets<Mesh>>().add(mesh);
    world.spawn((Mesh3d(mesh), MeshMaterial3d(material)));
    scene.readback("editable tint", |_, image| {
        let color = image
            .get_color_at(View::CENTER, View::CENTER)
            .unwrap()
            .to_srgba();
        assert!(
            (color.red - 128. / 255.).abs() < 0.03
                && color.green < 0.03
                && color.blue < 0.03,
            "{color:?}"
        );
    });
}

/// Single-sample PBR reads the normal attachment when enabled, which the voxel prepass never
/// writes.
/// A camera with a normal prepass must still light the slope from the terrain's own normal.
#[test]
#[ignore = "requires a GPU adapter for offscreen readback"]
fn tilted_cutout_lighting_matches_the_normal_prepass() {
    use bevy::core_pipeline::prepass::NormalPrepass;
    let mut scene = Scene::new(&[View::Dry], UVec2::splat(View::SIZE));
    let camera = scene.views[0].1;
    let world = scene.app.world_mut();
    // The plane z = x faces the light at (-1, 0, 1).
    for (mut transform, mut light) in world
        .query::<(&mut Transform, &mut DirectionalLight)>()
        .iter_mut(world)
    {
        *transform =
            Transform::default().looking_to(Vec3::new(1., 0., -1.), Vec3::Y);
        // Tuned for Bevy's default EV 9.7; the fixture camera's EV 13 needs 2^3.3 times more.
        light.illuminance = 8000.;
        light.shadow_maps_enabled = false;
    }
    let mut buffers = MeshBuffers::builder()
        .indices(vec![0, 1, 2, 0, 2, 3])
        .build();
    for (x, y) in [(-0.3, -0.3), (0.3, -0.3), (0.3, 0.3), (-0.3, 0.3)] {
        buffers.push(
            PackedVertex::builder()
                .position(Vec3::new(x, y, x))
                .face(PackedVertex::TILTED)
                .light(3)
                .build(),
        );
    }
    let material = world.resource::<VoxelMaterials>().cutout.clone();
    let mesh = world
        .resource_mut::<Assets<Mesh>>()
        .add(buffers.into_mesh(RenderAssetUsages::all()));
    world.spawn((Mesh3d(mesh), MeshMaterial3d(material)));
    let mut red = 0.;
    scene.readback("forward slope", |_, image| {
        red = image
            .get_color_at(View::CENTER, View::CENTER)
            .unwrap()
            .to_linear()
            .red;
        assert!(
            (0.06..0.95).contains(&red),
            "the slope must be lit without clipping: {red}"
        );
    });
    scene
        .app
        .world_mut()
        .entity_mut(camera)
        .insert(NormalPrepass);
    scene.readback("normal prepass slope", |_, image| {
        let actual = image
            .get_color_at(View::CENTER, View::CENTER)
            .unwrap()
            .to_linear()
            .red;
        assert!(
            (actual - red).abs() < 0.035,
            "forward {red}, prepass {actual}"
        );
    });
}
