//! Light the voxel shader adds outside Bevy's PBR, and texture emission, follow the camera's
//! exposure like PBR light does.

use bevy::mesh::MeshTag;

use super::*;

/// Spawns one unshaded item quad per `(x, layer, light tag)` in front of the dry camera; the
/// tag packs the sky deficit and lamp level the quad is lit with.
fn spawn_quads(scene: &mut Scene, quads: &[(f32, u16, u32)]) {
    let world = scene.app.world_mut();
    let material = world.resource::<VoxelMaterials>().solid.clone();
    for &(x, layer, tag) in quads {
        let quad = packed_rectangle(
            0.12,
            0.4,
            PackedVertex::builder()
                .layer(layer)
                .item_light(true)
                .paint(UNSHADED)
                .build(),
        );
        let mesh = world.resource_mut::<Assets<Mesh>>().add(quad);
        world.spawn((
            Mesh3d(mesh),
            MeshMaterial3d(material.clone()),
            MeshTag::new(tag),
            Transform::from_xyz(x, 0., 0.3),
        ));
    }
}

/// Sets the dry camera's exposure.
fn expose(scene: &mut Scene, ev100: f32) {
    let camera = scene.views.first().expect("dry camera").1;
    scene
        .app
        .world_mut()
        .entity_mut(camera)
        .insert(Exposure { ev100 });
}

/// Linear red at each pixel column of the center row.
fn reds<const N: usize>(
    scene: &mut Scene,
    label: &str,
    columns: [u32; N],
) -> [f32; N] {
    let mut reds = [0.0; N];
    scene.readback(label, |_, image| {
        reds = columns.map(|x| {
            image
                .get_color_at(x, View::CENTER)
                .expect("sample pixel")
                .to_linear()
                .red
        });
    });
    reds
}

/// Pixel columns of quads at x = -0.18, 0 and 0.18.
const COLUMNS: [u32; 3] = [12, 32, 52];

/// One EV more halves both lamp light in a sealed cell and daylight on an unshaded face.
#[test]
#[ignore = "requires a graphics adapter; run with --ignored"]
fn custom_light_follows_exposure() {
    let mut scene = Scene::new(&[View::Dry], UVec2::splat(View::SIZE));
    // Red pane texture: a lamp-15 sealed cell, then open sky without lamps.
    spawn_quads(&mut scene, &[(-0.18, 0, 0xFF), (0.18, 0, 0x00)]);
    let columns = [COLUMNS[0], COLUMNS[2]];
    expose(&mut scene, 14.0);
    let brighter = reds(&mut scene, "EV 14", columns);
    expose(&mut scene, 15.0);
    let darker = reds(&mut scene, "EV 15", columns);
    for ((label, bright), dark) in
        ["lamp", "daylight"].into_iter().zip(brighter).zip(darker)
    {
        assert!((bright - 0.5).abs() < 0.03, "{label} at EV 14: {bright}");
        assert!(
            (bright / dark - 2.0).abs() < 0.1,
            "{label}: EV 14 {bright}, EV 15 {dark}"
        );
    }
}

/// Bright texels of an emissive texture glow in a pitch-dark cell, scaled by exposure; texels
/// under the threshold and textures without emission stay dark.
#[test]
#[ignore = "requires a graphics adapter; run with --ignored"]
fn emissive_texels_glow_above_their_threshold() {
    let mut scene = Scene::new(&[View::Dry], UVec2::splat(View::SIZE));
    // Sky deficit 15 and no lamp: nothing lights these quads but their own emission.
    spawn_quads(
        &mut scene,
        &[(-0.18, GLOW, 0xF0), (0.0, DIM, 0xF0), (0.18, PLAIN, 0xF0)],
    );
    expose(&mut scene, 15.0);
    let [glow, dim, plain] = reds(&mut scene, "dark cell", COLUMNS);
    // White × strength 2 × a quarter of EV 13's exposure.
    let expected = EMISSION.strength * 0.25;
    assert!(
        (glow - expected).abs() < 0.03,
        "glow {glow}, expected {expected}"
    );
    assert!(dim < 0.01, "dim texels glowed: {dim}");
    assert!(plain < 0.01, "plain texture glowed: {plain}");

    // Compiled without emission, as the low preset renders, nothing glows.
    let world = scene.app.world_mut();
    let solid = world.resource::<VoxelMaterials>().solid.clone();
    world
        .resource_mut::<Assets<voxel_render::VoxelMaterial>>()
        .get_mut(&solid)
        .expect("solid material")
        .extension
        .features
        .emission = false;
    let [unlit, ..] = reds(&mut scene, "dark cell without emission", COLUMNS);
    assert!(unlit < 0.01, "emission compiled out still glowed: {unlit}");
}
