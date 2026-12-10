//! Classic rendering while shaders are off: light levels through the classic brightness
//! curve, facing shades multiplied in the classic game's gamma space, linear fog into the
//! horizon, translucent water without reflections and a short blue fog under water.

use voxel_render::{BorderFog, ClassicView, ShaderOptions, TerrainFog};

use super::ambient::quadrant;
use super::optics::{ABOVE, EXTENT, faced, horizontal};
use super::optics::{max_change, mean};
use super::*;

/// Ground sample points of the top-down eye: four quadrants around the origin.
const POINTS: [Vec3; 4] = [
    Vec3::new(-1.2, 0., -1.2),
    Vec3::new(1.2, 0., -1.2),
    Vec3::new(-1.2, 0., 1.2),
    Vec3::new(1.2, 0., 1.2),
];

/// A linear color as the classic game's gamma-space values.
fn srgb(color: Vec3) -> Vec3 {
    let srgb = Color::linear_rgb(color.x, color.y, color.z).to_srgba();
    Vec3::new(srgb.red, srgb.green, srgb.blue)
}

impl Scene {
    /// The top-down optics scene with the sun overhead and every voxel material classic.
    fn classic() -> Self {
        let mut scene = Self::optics();
        scene.aim_sun(Vec3::NEG_Y, Vec3::NEG_Z);
        let world = scene.app.world_mut();
        world.resource_scope(
            |world, mut assets: Mut<'_, Assets<VoxelMaterial>>| {
                world.resource::<VoxelMaterials>().set_features(
                    &mut assets,
                    ShaderOptions::classic().features(),
                );
            },
        );
        for (_, camera, _) in &scene.views {
            world.entity_mut(*camera).insert(ClassicView);
        }
        scene
    }
}

/// At noon, faces of one light level shade 1 : 0.8 : 0.6 : 0.5 for up, south, east and down,
/// in gamma space like the classic game.
#[test]
#[ignore = "requires a graphics adapter; run with --ignored"]
fn classic_faces_shade_by_facing() {
    let mut scene = Scene::classic();
    let quads: Vec<_> = POINTS
        .iter()
        .zip([Vec3::Y, Vec3::Z, Vec3::X, Vec3::NEG_Y])
        .map(|(&point, normal)| {
            let (min, max, y, mut vertex) = quadrant(point, 15, 0, false);
            vertex.face = PackedVertex::face_code(normal);
            (min, max, y, vertex)
        })
        .collect();
    scene.spawn_voxels(faced(&quads, ABOVE), false);
    for (view, colors) in scene.ground("facings", &POINTS) {
        // Full sky light at full daylight is (0.95, 0.97, 1) before shading; blue reads the
        // shade directly.
        for (color, shade) in colors.iter().zip([1.0, 0.8, 0.6, 0.5]) {
            let blue = srgb(*color).z;
            assert!(
                (blue - shade).abs() < 0.02,
                "{view}: blue {blue}, shade {shade}"
            );
        }
    }
}

/// Full sky light is far brighter than none, and block light alone is warm.
#[test]
#[ignore = "requires a graphics adapter; run with --ignored"]
fn classic_light_levels_and_warm_block_light() {
    let mut scene = Scene::classic();
    scene.spawn_ground(&[
        quadrant(POINTS[0], 15, 0, false),
        quadrant(POINTS[1], 0, 0, false),
        quadrant(POINTS[2], 0, 10, false),
    ]);
    for (view, colors) in scene.ground("levels", &POINTS[..3]) {
        let [open, dark, lamp] = [colors[0], colors[1], colors[2]].map(srgb);
        assert!(
            (open - Vec3::new(0.95, 0.97, 1.0)).abs().max_element() < 0.02,
            "{view}: open {open}"
        );
        // Unlit cells keep the floor of 0.05.
        assert!(
            (dark - Vec3::splat(0.05)).abs().max_element() < 0.02,
            "{view}: dark {dark}"
        );
        // Level 10: brightness 1/3, then the warm block light ramp.
        let expected = Vec3::new(1. / 3., 0.2533, 0.1556);
        assert!(
            (lamp - expected).abs().max_element() < 0.02,
            "{view}: lamp {lamp}"
        );
    }
}

/// Terrain past the fog's end takes the horizon color, nearer terrain keeps its own.
#[test]
#[ignore = "requires a graphics adapter; run with --ignored"]
fn classic_fog_fades_into_the_horizon() {
    let mut scene = Scene::classic();
    let near = Vec3::new(0.3, 0., 0.3);
    let far = Vec3::new(2.2, 0., 2.2);
    scene.spawn_ground(&[
        quadrant(near, 15, 0, false),
        quadrant(far, 15, 0, false),
    ]);
    scene.write_fog(
        TerrainFog::builder()
            .border(BorderFog {
                start: 2.0,
                end: 2.5,
            })
            .build(),
    );
    for (view, colors) in scene.ground("fog", &[near, far]) {
        let [clear, fogged] = [colors[0], colors[1]].map(srgb);
        assert!(
            (clear - Vec3::new(0.95, 0.97, 1.0)).abs().max_element() < 0.02,
            "{view}: near {clear}"
        );
        // The temperate horizon at full daylight.
        assert!(
            (fogged - Vec3::new(0.75, 0.85, 1.0)).abs().max_element() < 0.03,
            "{view}: far {fogged}"
        );
    }
}

/// Classic water is the 0.7-opaque texture over the bed, with no reflection on top.
#[test]
#[ignore = "requires a graphics adapter; run with --ignored"]
fn classic_water_is_translucent_without_reflection() {
    let mut scene = Scene::classic();
    let bed = PackedVertex::builder().layer(0).light(light(0)).build();
    scene.spawn_voxels(
        horizontal(&[(Vec2::splat(-8.), Vec2::splat(8.), -1., bed)], ABOVE),
        false,
    );
    let water = PackedVertex::builder()
        .layer(PLAIN)
        .light(light(0))
        .water(true)
        .build();
    scene.spawn_voxels(
        horizontal(&[(Vec2::splat(-8.), Vec2::splat(8.), 0., water)], ABOVE),
        true,
    );
    for (view, colors) in scene.ground("water", &POINTS[..1]) {
        // Both lit by full sky light, (0.95, 0.97, 1) in gamma space: white water blended at
        // 0.7 over the red bed leaves 0.7 of the water's green and blue.
        let lit = Vec3::new(0.95, 0.97, 1.0)
            .map(|c| Color::srgb(c, c, c).to_linear().red);
        let expected = lit * Vec3::new(1.0, 0.7, 0.7);
        assert!(
            (colors[0] - expected).abs().max_element() < 0.03,
            "{view}: {} vs {expected}",
            colors[0]
        );
    }
}

/// Under water the classic fog turns the ground blue over 16 blocks, with no other water
/// light on top.
#[test]
#[ignore = "requires a graphics adapter; run with --ignored"]
fn classic_underwater_fog_is_blue() {
    let mut scene = Scene::classic();
    scene.spawn_ground(&[quadrant(POINTS[0], 15, 0, false)]);
    scene.submerge(true);
    scene.write_fog(TerrainFog::builder().underwater(1.0).build());
    let frames = scene.ground("underwater", &POINTS[..1]);
    let lit = Vec3::new(0.95, 0.97, 1.0)
        .map(|c| Color::srgb(c, c, c).to_linear().red);
    let fog = Vec3::new(0.05, 0.15, 0.45)
        .map(|c| Color::srgb(c, c, c).to_linear().red);
    let share = (POINTS[0] - ABOVE).length() / 16.;
    let expected = lit.lerp(fog, share);
    for (view, colors) in frames {
        assert!(
            colors[0].z > colors[0].x + 0.05,
            "{view}: not blue {}",
            colors[0]
        );
        assert!(
            (colors[0] - expected).abs().max_element() < 0.03,
            "{view}: {} vs {expected}",
            colors[0]
        );
    }
}

/// Without the atmosphere, classic views paint their own sky: by day a light horizon rising
/// into a deeper blue, never the clear color.
#[test]
#[ignore = "requires a graphics adapter; run with --ignored"]
fn classic_sky_fills_background() {
    let mut scene = Scene::classic();
    scene.place_views(
        Transform::from_translation(ABOVE).looking_to(Vec3::NEG_Z, Vec3::Y),
    );
    let row = |frame: &[Vec3], y: u32| {
        srgb(mean(frame, EXTENT / 2 - 8..EXTENT / 2 + 8, y..y + 2))
    };
    for (view, frame) in scene.frames("sky") {
        let (top, horizon) = (row(&frame, 0), row(&frame, EXTENT / 2 - 1));
        // The temperate horizon at full daylight.
        assert!(
            (horizon - Vec3::new(0.75, 0.85, 1.0)).abs().max_element() < 0.03,
            "{view}: horizon {horizon}"
        );
        assert!(
            top.z > 0.95 && top.x < horizon.x - 0.1,
            "{view}: top {top}, horizon {horizon}"
        );
    }
}

/// Shaders off and back on renders the same frame as before, and the views get their
/// atmosphere and its light probe back.
#[test]
#[ignore = "requires a graphics adapter; run with --ignored"]
fn classic_round_trip_restores_the_frame() {
    let mut scene = Scene::optics();
    scene.aim_sun(Vec3::NEG_Y, Vec3::NEG_Z);
    scene.spawn_ground(&[
        quadrant(POINTS[0], 15, 0, false),
        quadrant(POINTS[3], 8, 4, false),
    ]);
    // Looking down at the ground and up into the sky, which the atmosphere paints.
    scene.place_views(
        Transform::from_translation(Vec3::new(0., 1., 3.))
            .looking_at(Vec3::new(0., 0.5, 0.), Vec3::Y),
    );
    let mut low = voxel_render::ShaderProfile::Low.options();
    // Native resolution, so the views render straight into their readback targets.
    low.post.render_scale = 1.;
    let world = scene.app.world_mut();
    for (_, camera, _) in &scene.views {
        world
            .entity_mut(*camera)
            .insert(CameraEnvironment::sky_bundle());
    }
    world.insert_resource(low);
    let before = scene.frames("shaders on");
    scene
        .app
        .world_mut()
        .insert_resource(ShaderOptions::classic());
    let classic = scene.frames("classic");
    scene.app.world_mut().insert_resource(low);
    let after = scene.frames("shaders on again");
    let whole = 0..EXTENT;
    for ((view, before), ((_, classic), (_, after))) in
        before.iter().zip(classic.iter().zip(&after))
    {
        let changed = max_change(before, classic, whole.clone(), whole.clone());
        assert!(
            changed > 0.05,
            "{view}: classic looked the same ({changed})"
        );
        let back = max_change(before, after, whole.clone(), whole.clone());
        assert!(
            back < 2. / 255.,
            "{view}: the round trip changed the frame by {back}"
        );
    }
    // The fixture's atmosphere barely shows in its frames, so its return is checked on the
    // cameras themselves.
    let world = scene.app.world_mut();
    for (view, camera, _) in &scene.views {
        let camera = world.entity(*camera);
        assert!(
            camera.contains::<bevy::pbr::AtmosphereSettings>()
                && camera
                    .contains::<bevy::light::AtmosphereEnvironmentMapLight>()
                && !camera.contains::<ClassicView>(),
            "{view:?}: the atmosphere did not come back"
        );
    }
}

/// Under water, the classic sky gives way to the water fog, so open water fades into the
/// same blue as the fogged ground.
#[test]
#[ignore = "requires a graphics adapter; run with --ignored"]
fn classic_sky_under_water_is_water_fog() {
    let mut scene = Scene::classic();
    scene.submerge(true);
    scene.write_fog(TerrainFog::builder().underwater(1.0).build());
    scene.place_views(
        Transform::from_translation(ABOVE).looking_to(Vec3::NEG_Z, Vec3::Y),
    );
    let fog = Vec3::new(0.05, 0.15, 0.45);
    for (view, frame) in scene.frames("underwater sky") {
        if view == "Dry" {
            continue;
        }
        let horizon = srgb(mean(
            &frame,
            EXTENT / 2 - 8..EXTENT / 2 + 8,
            EXTENT / 2 - 1..EXTENT / 2 + 1,
        ));
        assert!(
            (horizon - fog).abs().max_element() < 0.03,
            "{view}: open water shows {horizon}"
        );
    }
}
