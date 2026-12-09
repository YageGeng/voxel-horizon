//! Pixel regression for the same living fragment under noon, low sun and moonlit ambient light.
use super::{HOLD, Scene};
use bevy::light::Atmosphere;
use bevy::{camera::Exposure, prelude::*};
use voxel_render::DayTime;
use voxel_world::MiningDebris;

/// A neutral stone texel takes warm low-angle sunlight and blue ambient light after sunset.
#[test]
#[ignore = "requires a graphics adapter with compute and render readback"]
fn open_sky_fragments_follow_the_solar_spectrum() {
    let mut scene = Scene::new(true);
    scene
        .app
        .world_mut()
        .resource_mut::<voxel_world::StreamingConfig>()
        .max_in_flight = 4;
    let point = Vec3::new(16.5, 22., 16.5);
    scene.look_down(point, 0.65);
    let world = scene.app.world_mut();
    let mut cameras = world.query_filtered::<Entity, With<Camera3d>>();
    let camera = cameras.single(world).expect("one offscreen camera");
    world.entity_mut(camera).insert(Exposure {
        ev100: voxel_render::EyeAdaptation::BASE_EV,
    });
    world.insert_resource(DayTime {
        ticks: 6000,
        advance: false,
    });
    scene.emit(MiningDebris::Break {
        state: scene.state("stone"),
        cell: point.floor().as_ivec3(),
    });
    scene.wait_image("daylit stone", |image| {
        !image.pixels.is_empty() && image.mean_light() > 0.12
    });
    let colors = [6000, 11_400, 18_000].map(|ticks| {
        scene.app.world_mut().resource_mut::<DayTime>().ticks = ticks;
        scene.frames(6, HOLD);
        let sample = scene.capture();
        assert!(
            !sample.pixels.is_empty(),
            "missing particles at tick {ticks}"
        );
        sample.pixels.iter().map(|(_, color)| *color).sum::<Vec3>()
            / sample.pixels.len() as f32
    });
    let [noon, low_sun, midnight] = colors;
    eprintln!(
        "Open-sky fragment sRGB at noon, low sun and midnight: {colors:?}"
    );
    // Normalize to the very same texels at noon to remove the stone pack's slight warm tint.
    let dusk = low_sun / noon;
    let night = midnight / noon;
    assert!(
        dusk.x > dusk.z * 1.06,
        "low sun must redden the same stone: {colors:?}"
    );
    assert!(
        night.z > night.x * 1.25 && night.x < 0.9,
        "night must take the terrain's blue ambient light: {colors:?}"
    );
    // Lightweight previews can retain a world clock while providing no atmosphere at all.
    let world = scene.app.world_mut();
    let atmosphere = world
        .query_filtered::<Entity, With<Atmosphere>>()
        .single(world)
        .expect("world atmosphere");
    world.entity_mut(atmosphere).remove::<Atmosphere>();
    scene.frames(6, HOLD);
    let sample = scene.capture();
    assert!(
        !sample.pixels.is_empty(),
        "removing the atmosphere hid the effect"
    );
    let neutral = sample.pixels.iter().map(|(_, color)| *color).sum::<Vec3>()
        / sample.pixels.len() as f32;
    assert!(
        (neutral - noon).abs().max_element() < 0.05,
        "atmosphere-free preview at midnight must use neutral daylight: {neutral} vs {noon}"
    );
}
