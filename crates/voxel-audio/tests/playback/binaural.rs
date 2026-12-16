//! Offline acoustic checks use the same request, transform and decoding path as the device mixer.

use std::sync::Arc;

use bevy::{prelude::*, state::app::StatesPlugin};
use rodio::Source;
use voxel_assets::SoundClip;
use voxel_audio::{
    BinauralSound, BinauralStream, DrySound, GAME_LISTENER, SoundPosition,
    SoundRequest, VoiceLowPass, VoxelAudioPlugin,
};
use voxel_core::GameState;

use super::{CHIME, play};

/// A headless scene with transform propagation and encoded clips.
struct Scene {
    app: App,
    listener: Entity,
    clip: SoundClip,
}

impl Scene {
    /// Installs the production renderer without opening a device.
    fn new(bytes: &[u8]) -> Self {
        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            AssetPlugin::default(),
            StatesPlugin,
            bevy::transform::TransformPlugin,
        ))
        .insert_state(GameState::InGame)
        .init_asset::<AudioSource>()
        .add_plugins(VoxelAudioPlugin);
        app.finish();
        app.cleanup();
        let listener = app.world_mut().spawn(GAME_LISTENER).id();
        let clip = SoundClip::from_bytes(
            Arc::from(bytes),
            &mut app.world_mut().resource_mut::<Assets<AudioSource>>(),
        )
        .expect("valid packed clip");
        Self {
            app,
            listener,
            clip,
        }
    }

    /// Receives the stereo stream that Bevy would hand to its device sink.
    fn play(
        &mut self,
        position: SoundPosition,
        pitch: f32,
        looping: bool,
    ) -> BinauralStream {
        let request = SoundRequest::builder()
            .source(self.clip.clone())
            .position(position)
            .pitch(pitch)
            .looping(looping)
            .build();
        let voice = play(&mut self.app, request).expect("valid voice");
        self.app.world_mut().run_schedule(PostUpdate);
        let world = self.app.world();
        let handle = &world
            .get::<AudioPlayer<BinauralSound>>(voice.entity())
            .expect("propagated stereo voice")
            .0;
        world
            .resource::<Assets<BinauralSound>>()
            .get(handle)
            .expect("resident voice")
            .decoder()
    }
}

/// Computes ear energy and a normalized high-frequency measure, independent of overall gain.
fn ear_response(samples: &[f32], channel: usize) -> (f64, f64) {
    let mut energy = 0.;
    let mut difference = 0.;
    let mut last = 0.;
    for x in samples
        .iter()
        .skip(channel)
        .step_by(2)
        .copied()
        .map(f64::from)
    {
        energy += x * x;
        difference += (x - last).powi(2);
        last = x;
    }
    (energy, difference / energy)
}

const WIND: &[u8] = include_bytes!(
    "../../../../assets/content/assets/horizon/sounds/ambient/wind.ogg"
);

/// Front/back and elevation change the spectrum even on the midline; distance changes gain.
#[test]
fn measured_filters_encode_elevation_and_front_back() {
    let mut scene = Scene::new(WIND);
    let mut response = |p| {
        let stereo: Vec<_> = scene
            .play(SoundPosition::World(p), 1., false)
            // Compare the primed block, independently of the streaming worker's scheduling.
            .take(3072)
            .collect();
        assert_eq!(stereo.len(), 3072);
        ear_response(&stereo, 0)
    };
    let (front, front_colour) = response(Vec3::NEG_Z);
    let (_, rear_colour) = response(Vec3::Z);
    let (_, up_colour) = response(Vec3::Y);
    let (_, down_colour) = response(Vec3::NEG_Y);
    let (distant, _) = response(2. * Vec3::NEG_Z);
    assert!(
        (front_colour / rear_colour - 1.).abs() > 0.02,
        "{front_colour} {rear_colour}"
    );
    assert!(
        (up_colour / down_colour - 1.).abs() > 0.02,
        "{up_colour} {down_colour}"
    );
    assert!((distant / front - 1. / 16.).abs() < 1e-4);
}

/// A distant thunder front keeps its gain when the camera moves far from the origin.
#[test]
fn distant_bearing_follows_rotation_without_distance_attenuation() {
    let mut scene = Scene::new(WIND);
    let sample = |scene: &mut Scene| {
        let stereo: Vec<_> = scene
            .play(SoundPosition::Direction(Vec3::X * 328.), 1., false)
            .take(3072)
            .collect();
        (ear_response(&stereo, 0).0, ear_response(&stereo, 1).0)
    };
    let base = sample(&mut scene);
    let listener = scene.listener;
    scene
        .app
        .world_mut()
        .entity_mut(listener)
        .insert(Transform::from_xyz(-5833., 18., 2849.));
    let moved = sample(&mut scene);
    assert!(base.0 > 0. && base.1 > base.0);
    assert!((moved.1 / base.1 - 1.).abs() < 1e-4);
    scene
        .app
        .world_mut()
        .get_mut::<Transform>(listener)
        .unwrap()
        .rotate_y(std::f32::consts::PI);
    let turned = sample(&mut scene);
    assert!(turned.0 > turned.1);
}

/// The same live stream swaps ears when the listener turns and when its owner moves, across dry loops.
#[test]
fn moving_emitter_and_turning_listener_steer_the_existing_loop() {
    let mut scene = Scene::new(CHIME);
    let owner = scene
        .app
        .world_mut()
        .spawn(Transform::from_translation(Vec3::NEG_X))
        .id();
    let mut stream = scene.play(SoundPosition::Attached(owner), 1., true);
    for step in 0..3 {
        match step {
            1 => {
                scene
                    .app
                    .world_mut()
                    .get_mut::<Transform>(scene.listener)
                    .unwrap()
                    .rotation = Quat::from_rotation_y(std::f32::consts::PI)
            },
            2 => {
                scene
                    .app
                    .world_mut()
                    .get_mut::<Transform>(owner)
                    .unwrap()
                    .translation = Vec3::X
            },
            _ => {},
        }
        scene.app.world_mut().run_schedule(PostUpdate);
        // Discard the crossfade, then consume more than one full 0.5-second source loop.
        let samples: Vec<_> = stream.by_ref().skip(1024).take(60_000).collect();
        assert_eq!(samples.len(), 60_000);
        let left = ear_response(&samples, 0).0;
        let right = ear_response(&samples, 1).0;
        if step == 1 {
            assert!(right > left, "{left} {right}");
        } else {
            assert!(left > right, "{left} {right}");
        }
    }
}

/// A one-shot drains the FIR history once; pitching the dry source halves only its dry duration.
#[test]
fn pitch_and_one_shot_tail_at_the_measurement_rate() {
    let mut scene = Scene::new(CHIME);
    // Derive the expected tail from the shipped measurement, independently of the renderer.
    let rate = std::num::NonZeroU32::new(44_100).unwrap();
    let profile = sofar::reader::OpenOptions::new()
        .sample_rate(rate.get() as f32)
        .open_data(include_bytes!("../../data/MIT_KEMAR_normal_pinna.sofa"))
        .unwrap();
    let tail = profile.filter_len() - 1;
    let request = SoundRequest::builder().source(scene.clip.clone()).build();
    let listener = play(&mut scene.app, request).unwrap();
    let world = scene.app.world();
    let player = world
        .get::<AudioPlayer<DrySound>>(listener.entity())
        .unwrap();
    let dry = world.resource::<Assets<DrySound>>().get(&player.0).unwrap();
    let resampled = |pitch| {
        rodio::source::UniformSourceIterator::new(
            dry.decoder().speed(pitch),
            std::num::NonZeroU16::MIN,
            rate,
        )
        .count()
    };
    let frames = resampled(1.);
    let doubled = resampled(2.);
    let normal = scene.play(SoundPosition::World(Vec3::ZERO), 1., false);
    assert_eq!(normal.sample_rate(), rate);
    assert_eq!(normal.channels().get(), 2);
    let normal = normal.count() / 2;
    let fast = scene
        .play(SoundPosition::World(Vec3::ZERO), 2., false)
        .count()
        / 2;
    assert_eq!(normal, frames + tail);
    assert_eq!(fast, doubled + tail);
    assert!(
        doubled.abs_diff(frames / 2) < frames / 200,
        "normal={normal}, fast={fast}, tail={tail}"
    );
}

/// A wide source has parallax at full caller-managed gain. Immersion must
/// darken the already playing stream even while its position is unchanged.
#[test]
fn area_voices_keep_their_gain_and_apply_live_muffling() {
    let mut scene = Scene::new(CHIME);
    let mut stream = scene.play(SoundPosition::Area(Vec3::X * 15.), 1., true);
    let near = scene.play(SoundPosition::World(Vec3::X), 1., true);
    let sample: Vec<_> = stream.by_ref().take(4096).collect();
    assert!(near.take(4096).eq(sample));
    let world = scene.app.world_mut();
    world
        .get_mut::<Transform>(scene.listener)
        .unwrap()
        .translation = Vec3::X * 20.;
    world.run_schedule(PostUpdate);
    let moved: Vec<_> = stream.by_ref().skip(2048).take(48_000).collect();
    let (left, bright) = ear_response(&moved, 0);
    assert!(left > ear_response(&moved, 1).0);
    for mut cutoff in world.query::<&mut VoiceLowPass>().iter_mut(world) {
        *cutoff = VoiceLowPass::from_hz(650.);
    }
    world.run_schedule(PostUpdate);
    let dark: Vec<_> = stream.by_ref().skip(2048).take(48_000).collect();
    let (damped, colour) = ear_response(&dark, 0);
    assert!(
        damped > 0. && damped < left && colour < bright,
        "{damped} {left} {colour} {bright}"
    );
}

/// A large radial move with sub-threshold rotation changes live gain while retaining the published direction.
#[test]
fn radial_motion_updates_only_the_distance_fader() {
    let mut scene = Scene::new(CHIME);
    let owner = scene
        .app
        .world_mut()
        .spawn(Transform::from_translation(Vec3::X))
        .id();
    let mut actual = scene.play(SoundPosition::Attached(owner), 1., true);
    let mut expected = scene.play(SoundPosition::World(Vec3::X), 1., true);
    let above = scene.play(SoundPosition::World(Vec3::Y), 1., true);
    // A 0.4-degree change stays below the half-degree steering threshold.
    let offset = Vec3::new(2., 0.014, 0.);
    let world = scene.app.world_mut();
    world.get_mut::<Transform>(owner).unwrap().translation = offset;
    world.run_schedule(PostUpdate);
    // Compare samples after the ramp and filter history. Any steering would change the spectrum.
    let skip = 4096;
    let gain = offset.length_squared().recip();
    let mut energy = 0.;
    for (sample, dry) in actual
        .by_ref()
        .skip(skip)
        .zip(expected.by_ref().skip(skip))
        .take(4096)
    {
        energy += dry * dry;
        assert!((sample - dry * gain).abs() < 1e-5);
    }
    assert!(energy > 0.01);
    // A large turn must then switch from right-biased playback to the overhead response.
    world.get_mut::<Transform>(owner).unwrap().translation = Vec3::Y;
    world.run_schedule(PostUpdate);
    let overhead: Vec<_> = actual.skip(skip).take(4096).collect();
    let reference: Vec<_> = expected.skip(skip).take(4096).collect();
    assert!(ear_response(&reference, 1).0 > ear_response(&reference, 0).0);
    // Match a time-aligned, stationary overhead source sample for sample. A merely
    // centered pan or a front-facing filter would also balance the two ear energies.
    let fixed: Vec<_> = above.skip(skip + 4096 + skip).take(4096).collect();
    assert_eq!(overhead.len(), 4096);
    assert_eq!(fixed.len(), overhead.len());
    assert!(ear_response(&fixed, 0).0 > 0.);
    assert!(
        overhead
            .iter()
            .zip(fixed)
            .all(|(a, b)| (a - b).abs() < 1e-5)
    );
}

/// Both custom source types have an actual backend reader after plugin finalization in either order.
#[test]
fn backend_registration_is_independent_of_plugin_order() {
    use bevy::audio::AudioPlugin;
    for backend_first in [true, false] {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default(), StatesPlugin))
            .insert_state(GameState::InGame);
        if backend_first {
            app.add_plugins((AudioPlugin::default(), VoxelAudioPlugin));
        } else {
            app.add_plugins((VoxelAudioPlugin, AudioPlugin::default()));
        }
        app.finish();
        app.cleanup();
        app.update();
        let world = app.world();
        let schedule = world.resource::<Schedules>().get(PostUpdate).unwrap();
        let volume = world.component_id::<GlobalVolume>().unwrap();
        for assets in [
            world.component_id::<Assets<BinauralSound>>().unwrap(),
            world.component_id::<Assets<DrySound>>().unwrap(),
        ] {
            // The backend reads both global volume and the source assets. HRTF steering writes the latter.
            assert!(
                schedule.systems_with_access().unwrap().any(|(_, system)| {
                    let access = system.access().to_filtered_access_set();
                    let access = access.combined_access();
                    access.has_read(volume)
                        && access.has_read(assets)
                        && !access.has_write(assets)
                }),
                "missing audio backend reader, backend_first={backend_first}"
            );
        }
    }
}
