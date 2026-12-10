//! GPU check that water seen from the air lets through less of its bed as the bed deepens.

use super::*;

/// Terrain skips the depth prepass, so water finds its bed only through the opaque depth the
/// water plugin copies between the opaque and transparent passes. Without that copy every
/// bed reads as bottomless and both depths give the same pixel.
#[test]
#[ignore = "requires a graphics adapter; run with --ignored"]
fn deeper_beds_show_through_less() {
    bed_depth_contrast(false);
}

/// The same in views with the scene color copy, where water draws in the transmissive pass
/// and reads the bed from the prepass depth.
#[test]
#[ignore = "requires a graphics adapter; run with --ignored"]
fn deeper_beds_show_through_less_with_optics() {
    bed_depth_contrast(true);
}

/// Deepens the bed behind a water face, with water optics when `optics`, and checks that
/// only the bed light crossing the water changes.
fn bed_depth_contrast(optics: bool) {
    let views =
        [Msaa::Off, Msaa::Sample4].map(|msaa| View::Perspective(msaa, 0.1));
    let mut scene = Scene::new(&views, UVec2::splat(View::SIZE));
    scene.submerge(false);
    scene.water_optics(optics, voxel_render::WaterFeatures::default());
    let world = scene.app.world_mut();
    // The depth comparison measures transmitted bed light. A head-on solar glint clips the
    // readback's normalized color range before its two samples can be subtracted.
    // The reference lights the bed with full daylight, so the water face, which the sun
    // shining along the view sees in front of the bed, must not shade it.
    for mut sun in world.query::<&mut DirectionalLight>().iter_mut(world) {
        sun.illuminance = 0.;
        sun.shadow_maps_enabled = false;
    }
    // Only the bed and the water face below are in view.
    let fixture: Vec<_> = world
        .query_filtered::<Entity, With<Mesh3d>>()
        .iter(world)
        .collect();
    for entity in fixture {
        world.despawn(entity);
    }
    let materials = world.resource::<VoxelMaterials>();
    let (solid, glass) =
        (materials.solid.clone(), materials.translucent.clone());
    // Layer 0 is red with alpha 160: an opaque red bed, and a water face whose texture
    // passes 95/255 of the light reaching it.
    let face = |water: bool| {
        packed_rectangle(
            16.0,
            16.0,
            PackedVertex::builder()
                .layer(0)
                .light(light(0))
                .paint(UNSHADED)
                .water(water)
                .build(),
        )
    };
    let (bed, surface) = {
        let mut meshes = world.resource_mut::<Assets<Mesh>>();
        (meshes.add(face(false)), meshes.add(face(true)))
    };
    let bed = world
        .spawn((
            Mesh3d(bed),
            MeshMaterial3d(solid),
            Transform::from_xyz(0.0, 0.0, -2.5),
        ))
        .id();
    world.spawn((
        Mesh3d(surface),
        MeshMaterial3d(glass),
        Transform::from_xyz(0.0, 0.0, -0.5),
    ));

    // Center pixel of every view in linear RGB, in a fixed view order.
    let center = |scene: &mut Scene, stage: &str| {
        let mut pixels = Vec::new();
        scene.readback(stage, |view, image| {
            let pixel = image
                .get_color_at(View::CENTER, View::CENTER)
                .expect("center pixel")
                .to_linear()
                .to_vec3();
            pixels.push((format!("{view:?}"), pixel));
        });
        pixels.sort_by(|a, b| a.0.cmp(&b.0));
        pixels
    };
    let shallow = center(&mut scene, "bed two blocks deep");
    scene
        .app
        .world_mut()
        .get_mut::<Transform>(bed)
        .expect("bed keeps its transform")
        .translation
        .z = -12.5;
    let deep = center(&mut scene, "bed twelve blocks deep");

    // Reflection, texture and the water's own light do not depend on the bed, so only the
    // bed's light crossing the water changes: the light entering past the head-on Fresnel
    // reflectance and the texture, times the change in transmission, times the bed's
    // contrast with the scattering of untinted water under full skylight.
    let entering = (1.0 - 0.02) * (1.0 - 160.0 / 255.0);
    let water = Vec3::new(0.01002, 0.14732, 0.22341);
    let trans = |path: f32| (-0.075 * path).exp();
    let expected = (Vec3::X - water) * entering * (trans(2.0) - trans(12.0));
    for ((view, shallow), (_, deep)) in shallow.iter().zip(&deep) {
        let change = shallow - deep;
        assert!(
            change.abs_diff_eq(expected, 0.012),
            "{view}: deepening the bed changed {shallow} to {deep}, by {change}, expected {expected}"
        );
    }
}
