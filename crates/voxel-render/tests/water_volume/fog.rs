//! Fog layers over voxel surfaces: morning mist by its analytic optical depth, cave fog with
//! its warm glow near lamps, and the sun's glow in the haze.

use bevy::asset::RenderAssetUsages;
use bevy::light::EnvironmentMapLight;
use bevy::render::render_resource::{
    TextureViewDescriptor, TextureViewDimension,
};
use voxel_assets::GameState;
use voxel_render::{
    BorderFog, EyeAdaptation, FogLayers, FogSettings, HeightLayer,
    VoxelMaterial,
};

use super::*;

/// The test sky's exposed color.
const FOG: Vec3 = Vec3::splat(0.5);
/// Linear value of the [`DIM`] layer's grey 51.
const DIM_LINEAR: f32 = 0.0331;

/// A uniform environment cube map whose radiance the fixture camera's EV 13 exposure turns
/// into [`FOG`], for diffuse and specular light alike, so the fog color is predictable.
pub(super) fn solid_environment(world: &mut World) -> EnvironmentMapLight {
    split_environment(world, FOG, FOG)
}

/// An environment cube map whose radiance the fixture camera's exposure turns into `above`
/// over the horizon and `below` under it, like a sky over dark ground.
fn split_environment(
    world: &mut World,
    above: Vec3,
    below: Vec3,
) -> EnvironmentMapLight {
    /// Texels per cube face edge, about 1.4 degrees each, so the horizon is a sharp edge
    /// like the atmosphere's; the upper half of each side face is sky.
    const SIDE: u32 = 64;
    let exposure = Exposure {
        ev100: EyeAdaptation::BASE_EV,
    }
    .exposure();
    let mut image = Image::new_fill(
        Extent3d {
            width: SIDE,
            height: SIDE,
            depth_or_array_layers: 6,
        },
        TextureDimension::D2,
        &[0; 8],
        TextureFormat::Rgba16Float,
        RenderAssetUsages::all(),
    );
    let color = |radiance: Vec3| {
        let radiance = radiance / exposure;
        Color::linear_rgb(radiance.x, radiance.y, radiance.z)
    };
    // Faces in +X, -X, +Y, -Y, +Z, -Z order; side faces run from +Y at row 0 down.
    for face in 0..6 {
        for y in 0..SIDE {
            let sky = match face {
                2 => true,
                3 => false,
                _ => y < SIDE / 2,
            };
            for x in 0..SIDE {
                image
                    .set_color_at_3d(
                        x,
                        y,
                        face,
                        color(if sky { above } else { below }),
                    )
                    .expect("cube face texel");
            }
        }
    }
    image.texture_view_descriptor = Some(TextureViewDescriptor {
        dimension: Some(TextureViewDimension::Cube),
        ..default()
    });
    let cube = world.resource_mut::<Assets<Image>>().add(image);
    EnvironmentMapLight {
        diffuse_map: cube.clone(),
        specular_map: cube,
        intensity: 1.0,
        ..default()
    }
}

/// The dry view alone, with the fixture's walls and panes removed and the test sky attached.
fn fog_scene() -> Scene {
    let mut scene = Scene::new(&[View::Dry], UVec2::splat(View::SIZE));
    scene.clear_fixture();
    let environment = solid_environment(scene.app.world_mut());
    let camera = scene.views.first().expect("dry camera").1;
    scene.app.world_mut().entity_mut(camera).insert(environment);
    scene
}

/// Compiles the terrain material with only `layers` of fog.
fn compile_layers(scene: &mut Scene, layers: FogLayers) {
    let world = scene.app.world_mut();
    let solid = world.resource::<VoxelMaterials>().solid.clone();
    world
        .resource_mut::<Assets<VoxelMaterial>>()
        .get_mut(&solid)
        .expect("solid material")
        .extension
        .features
        .fog = layers;
}

/// An unshaded terrain quad of texture `layer` and light `levels`, centered at `(x, 0, z)`.
fn spawn_wall(
    scene: &mut Scene,
    layer: u16,
    levels: u16,
    x: f32,
    z: f32,
    width: f32,
) {
    let world = scene.app.world_mut();
    let material = world.resource::<VoxelMaterials>().solid.clone();
    let quad = packed_rectangle(
        width,
        24.0,
        PackedVertex::builder()
            .layer(layer)
            .light(light(levels))
            .paint(UNSHADED)
            .build(),
    );
    let mesh = world.resource_mut::<Assets<Mesh>>().add(quad);
    world.spawn((
        Mesh3d(mesh),
        MeshMaterial3d(material),
        Transform::from_xyz(x, 0., z),
    ));
}

/// Every fog layer compiled in.
const ALL_LAYERS: FogLayers = FogLayers {
    cave: true,
    mist: true,
    sun_glow: true,
};

/// Mist hazes a level ray by its analytic optical depth, and vanishes when compiled out.
#[test]
#[ignore = "requires a graphics adapter; run with --ignored"]
fn morning_mist_hazes_by_its_optical_depth() {
    let mut scene = fog_scene();
    // A white wall 20 blocks from the eye, which stands on the mist's floor.
    spawn_wall(&mut scene, PLAIN, 0, 0., -18.99, 40.);
    scene.write_fog(
        TerrainFog::builder()
            .haze(HeightLayer::HAZE.scaled(0.))
            .mist(HeightLayer {
                density: 0.05,
                floor: 0.,
                height: 10.,
            })
            .build(),
    );
    compile_layers(&mut scene, ALL_LAYERS);
    let misty = scene.pixel("mist", View::CENTER, View::CENTER);
    let expected = Vec3::ONE.lerp(FOG, 1. - (-0.05_f32 * 20.).exp());
    assert!(
        misty.abs_diff_eq(expected, 0.02),
        "{misty}, expected {expected}"
    );
    compile_layers(
        &mut scene,
        FogLayers {
            mist: false,
            ..ALL_LAYERS
        },
    );
    let clear = scene.pixel("mist compiled out", View::CENTER, View::CENTER);
    assert!(clear.abs_diff_eq(Vec3::ONE, 0.02), "{clear}");
}

/// Cave fog darkens distance toward its dark blue-grey and turns warm next to lamps, even in
/// a view without an environment map.
#[test]
#[ignore = "requires a graphics adapter; run with --ignored"]
fn cave_fog_darkens_distance_and_warms_near_lamps() {
    let mut scene = fog_scene();
    // Dark walls 30 blocks away: without lamps on the left, at lamp 15 on the right.
    spawn_wall(&mut scene, DIM, 0x00, -6.5, -28.99, 12.);
    spawn_wall(&mut scene, DIM, 0x0F, 6.5, -28.99, 12.);
    let (left, right) = (15, 49);
    let cave = |cave| {
        TerrainFog::builder()
            .haze(HeightLayer::HAZE.scaled(0.))
            .cave(cave)
            .build()
    };
    scene.write_fog(cave(0.));
    let lamp_clear = scene.pixel("no cave", right, View::CENTER);
    scene.write_fog(cave(1.));
    let dark = scene.pixel("cave, dark wall", left, View::CENTER);
    let lamp = scene.pixel("cave, lamp wall", right, View::CENTER);
    let share = 0.9 * (1. - (-0.015_f32 * 30.).exp());
    let expected =
        Vec3::splat(DIM_LINEAR).lerp(Vec3::new(0.13, 0.13, 0.15), share);
    assert!(
        dark.abs_diff_eq(expected, 0.02),
        "{dark}, expected {expected}"
    );
    assert!(
        lamp.x > lamp_clear.x + 0.1,
        "lamp {lamp}, clear {lamp_clear}"
    );
    assert!(
        lamp.x / lamp.z > dark.x / dark.z,
        "lamp {lamp}, dark {dark}"
    );
    // Cave fog needs no sky, so views without an environment map keep it.
    let camera = scene.views.first().expect("dry camera").1;
    scene
        .app
        .world_mut()
        .entity_mut(camera)
        .remove::<EnvironmentMapLight>();
    let bare = scene.pixel("cave without environment map", left, View::CENTER);
    assert!(
        bare.abs_diff_eq(expected, 0.02),
        "{bare}, expected {expected}"
    );
}

/// Haze scatters skylight, so it takes the same color looking a little up or a little down:
/// the dark ground under the horizon of the sky map must not tint fog below eye level, or a
/// seam follows the eye's horizon across the terrain.
#[test]
#[ignore = "requires a graphics adapter; run with --ignored"]
fn fog_color_does_not_change_at_the_eye_horizon() {
    let mut scene = fog_scene();
    let world = scene.app.world_mut();
    let environment = split_environment(world, FOG, Vec3::splat(0.1));
    let camera = scene.views.first().expect("dry camera").1;
    scene.app.world_mut().entity_mut(camera).insert(environment);
    // A wall 40 blocks ahead in haze dense enough to hide it entirely.
    spawn_wall(&mut scene, DIM, 0, 0., -38.99, 60.);
    scene.write_fog(
        TerrainFog::builder()
            .haze(HeightLayer {
                density: 0.5,
                floor: 100.,
                height: 48.,
            })
            .build(),
    );
    compile_layers(
        &mut scene,
        FogLayers {
            sun_glow: false,
            ..ALL_LAYERS
        },
    );
    // Ten degrees above and below the eye's horizon.
    let offset = 14;
    let up = scene.pixel(
        "fog above the horizon",
        View::CENTER,
        View::CENTER - offset,
    );
    let down = scene.pixel(
        "fog below the horizon",
        View::CENTER,
        View::CENTER + offset,
    );
    assert!(up.abs_diff_eq(down, 0.03), "above {up}, below {down}");
}

/// Beyond the loaded world, under the horizon, a world shows the haze's horizon color
/// rather than the ground of the sky map, so terrain fading out at the border meets the same
/// color behind it, at the border's distance like the terrain there.
#[test]
#[ignore = "requires a graphics adapter; run with --ignored"]
fn void_beyond_the_world_takes_the_horizon_fog() {
    let mut scene = fog_scene();
    let world = scene.app.world_mut();
    let environment = split_environment(world, FOG, Vec3::splat(0.1));
    let camera = scene.views.first().expect("dry camera").1;
    world.entity_mut(camera).insert(environment);
    // A world being played publishes its fog settings, whose border fade ends 40 blocks
    // out; the fixture has no terrain at all.
    world.insert_resource(State::new(GameState::InGame));
    world.insert_resource(FogSettings {
        border: BorderFog {
            start: 20.,
            end: 40.,
        },
        sea_level: None,
    });
    // Ten degrees below the eye's horizon.
    let void =
        scene.pixel("void below the horizon", View::CENTER, View::CENTER + 14);
    assert!(void.abs_diff_eq(FOG, 0.03), "{void}, expected {FOG}");
}

/// Fog toward the sun is brighter than fog away from it; without the glow both match.
#[test]
#[ignore = "requires a graphics adapter; run with --ignored"]
fn sun_glow_brightens_fog_toward_the_sun() {
    let mut scene = fog_scene();
    spawn_wall(&mut scene, DIM, 0, 0., -18.99, 40.);
    scene.write_fog(
        TerrainFog::builder()
            .border(BorderFog::default())
            .haze(HeightLayer {
                density: 0.05,
                floor: 100.,
                height: 48.,
            })
            .build(),
    );
    // The camera looks down -Z; light traveling +Z comes from in front of it.
    let glow = |scene: &mut Scene, label: &str| {
        scene.aim_sun(Vec3::Z, Vec3::Y);
        let toward = scene.pixel(
            &format!("{label}: sun ahead"),
            View::CENTER,
            View::CENTER,
        );
        scene.aim_sun(-Vec3::Z, Vec3::Y);
        let away = scene.pixel(
            &format!("{label}: sun behind"),
            View::CENTER,
            View::CENTER,
        );
        (toward, away)
    };
    compile_layers(&mut scene, ALL_LAYERS);
    let (toward, away) = glow(&mut scene, "glow");
    assert!(
        toward.length() > away.length() + 0.01,
        "toward {toward}, away {away}"
    );
    compile_layers(
        &mut scene,
        FogLayers {
            sun_glow: false,
            ..ALL_LAYERS
        },
    );
    let (toward, away) = glow(&mut scene, "no glow");
    assert!(
        toward.abs_diff_eq(away, 0.005),
        "toward {toward}, away {away}"
    );
}
