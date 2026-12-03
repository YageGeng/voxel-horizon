//! GPU checks for the two voxel vertex layouts and normal prepass.

use super::*;
use voxel_render::IntoEditableMesh;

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

/// Single-sample PBR reads the normal attachment when enabled. Both paths must light the same slope.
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
        light.illuminance = 800.;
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
