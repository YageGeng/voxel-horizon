//! GPU checks for voxel vertex layouts, tiled face edges and the normal prepass.

use super::*;
use voxel_assets::TextureArrayBuilder;
use voxel_render::IntoEditableMesh;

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
