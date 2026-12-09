//! Water scatters the sky's light of the time of day, so it darkens at night with the ground
//! around it instead of glowing as at midday.

use voxel_render::{DayTime, Daylight, SkyLight};

use super::*;

/// Underwater with nothing but water in view, every channel of the scattered light follows
/// the sky light: midnight's dim blue scales the midday color channel by channel.
#[test]
#[ignore = "requires a graphics adapter; run with --ignored"]
fn night_sky_light_dims_water_scatter() {
    let mut scene = Scene::new(
        &[View::Perspective(Msaa::Off, 0.1)],
        UVec2::splat(View::SIZE),
    );
    let world = scene.app.world_mut();
    world.insert_resource(ClearColor(Color::BLACK));
    // Only water stays in view: no wall or panes behind it.
    let fixture = world
        .query_filtered::<Entity, With<Mesh3d>>()
        .iter(world)
        .collect::<Vec<_>>();
    for entity in fixture {
        world.despawn(entity);
    }
    // Linear RGB at the center of the view.
    let center = |scene: &mut Scene, stage: &str| {
        let mut pixel = Vec3::ZERO;
        scene.readback(stage, |_, image| {
            pixel = image
                .get_color_at(View::CENTER, View::CENTER)
                .expect("center pixel")
                .to_linear()
                .to_vec3();
        });
        pixel
    };
    let midday = center(&mut scene, "midday sky light");
    assert!(midday.z > 0.05, "water scatters no light: {midday}");

    let midnight_time = DayTime {
        ticks: 18_000,
        advance: false,
    };
    let daylight = Daylight::default();
    let night = daylight.sky_light(midnight_time);
    let world = scene.app.world_mut();
    let sky = world.resource::<SkyLight>().clone();
    sky.set(
        &mut world.resource_mut::<Assets<ShaderBuffer>>(),
        &daylight,
        midnight_time,
    );
    let midnight = center(&mut scene, "midnight sky light");
    let expected = midday * night;
    assert!(
        midnight.abs_diff_eq(expected, 0.006),
        "midnight {midnight}, expected {expected} from midday {midday}"
    );
}
