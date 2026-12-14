//! Pixel regression for the same living fragment under noon, low sun and moonlit ambient light.
use super::{HOLD, Scene};
use bevy::light::Atmosphere;
use bevy::{camera::Exposure, prelude::*};
use voxel_core::DayTime;
use voxel_particles::MiningDebris;
use voxel_render::DayTimeVisuals;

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
        ticks: DayTime::DAY / 2,
        advance: false,
    });
    scene.emit(MiningDebris::Break {
        state: scene.state("stone"),
        cell: point.floor().as_ivec3(),
    });
    scene.wait_image("daylit stone", |image| {
        !image.pixels.is_empty() && image.mean_light() > 0.12
    });
    // Hold identical particles at noon, 17:24 low-angle sunlight and midnight.
    let colors = [DayTime::DAY / 2, 87 * DayTime::HOUR / 5, 0].map(|ticks| {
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

/// While shaders are off a fragment takes the classic light: midnight dims the same stone
/// by the classic sky factor, with no blue night light.
#[test]
#[ignore = "requires a graphics adapter with compute and render readback"]
fn classic_fragments_take_the_lightmap() {
    let mut scene = Scene::new(true);
    scene
        .app
        .world_mut()
        .resource_mut::<voxel_world::StreamingConfig>()
        .max_in_flight = 4;
    let point = Vec3::new(16.5, 22., 16.5);
    scene.look_down(point, 0.65);
    let world = scene.app.world_mut();
    // A classic view shows colors without tone mapping.
    let mut cameras = world.query_filtered::<Entity, With<Camera3d>>();
    let camera = cameras.single(world).expect("one offscreen camera");
    world
        .entity_mut(camera)
        .insert(bevy::core_pipeline::tonemapping::Tonemapping::None);
    world.insert_resource(voxel_render::ShaderOptions::classic());
    world.insert_resource(DayTime {
        ticks: DayTime::DAY / 2,
        advance: false,
    });
    scene.emit(MiningDebris::Break {
        state: scene.state("stone"),
        cell: point.floor().as_ivec3(),
    });
    scene.wait_image("classic stone", |image| {
        !image.pixels.is_empty() && image.mean_light() > 0.12
    });
    let [noon, midnight] = [DayTime::DAY / 2, 0].map(|ticks| {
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
    // The shader multiplies linear texels by the linear classic light, so in linear light
    // midnight is noon times the light at the night sky factor over the light at noon.
    let linear = |c: Vec3| Color::srgb(c.x, c.y, c.z).to_linear().to_vec3();
    let factor = DayTime {
        ticks: 0,
        advance: false,
    }
    .sky_factor();
    let open = Vec3::new(0.95, 0.97, 1.0);
    let expected = linear(open * factor) / linear(open);
    let night = linear(midnight) / linear(noon);
    assert!(
        (night - expected).abs().max_element() < 0.006,
        "classic night must dim every channel to {expected}: {night}"
    );
}

/// The classic sky paints only the background: debris, which never enters the prepass,
/// stays visible against the sky.
#[test]
#[ignore = "requires a graphics adapter with compute and render readback"]
fn classic_sky_keeps_fragments_in_front() {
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
    // Looking straight down, the classic sky is the temperate horizon everywhere; the clear
    // color matches it so the capture still tells fragments from the background.
    world.entity_mut(camera).insert((
        voxel_render::ClassicView,
        bevy::core_pipeline::prepass::DepthPrepass,
        Camera {
            clear_color: ClearColorConfig::Custom(Color::srgb(0.75, 0.85, 1.0)),
            ..default()
        },
    ));
    world.insert_resource(voxel_render::ShaderOptions::classic());
    world.insert_resource(DayTime {
        ticks: DayTime::DAY / 2,
        advance: false,
    });
    scene.emit(MiningDebris::Break {
        state: scene.state("stone"),
        cell: point.floor().as_ivec3(),
    });
    scene.wait_image("fragments over the classic sky", |image| {
        image.pixels.len() > 40
    });
}
