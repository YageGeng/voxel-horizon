//! Exercises gameplay requests against the real voice lifecycle without an output device.

mod binaural;

use std::sync::Arc;

use bevy::ecs::system::RunSystemOnce;
use bevy::prelude::*;
use bevy::state::app::StatesPlugin;
use voxel_assets::SoundClip;
use voxel_audio::{
    AudioPlayback, PlaybackError, SoundBus, SoundMix, SoundPosition,
    SoundRequest, VoiceId, VoiceVolume, VoxelAudioPlugin,
};
use voxel_core::GameState;
use voxel_core::ResourceLocation;

const CHIME: &[u8] = include_bytes!(
    "../../../../assets/content/assets/horizon/sounds/ui/chime.ogg"
);

/// Starts the gameplay state with a validated in-memory Ogg and no native audio plugin.
fn setup() -> (App, SoundClip) {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, AssetPlugin::default(), StatesPlugin))
        .insert_state(GameState::InGame)
        .init_asset::<AudioSource>()
        .add_plugins(VoxelAudioPlugin);
    app.finish();
    app.cleanup();
    app.update();
    let clip = SoundClip::from_bytes(
        Arc::from(CHIME),
        &mut app.world_mut().resource_mut::<Assets<AudioSource>>(),
    )
    .expect("shipped chime is valid Vorbis");
    (app, clip)
}

/// Runs a request through the public gameplay API and flushes its entity commands.
fn play(
    app: &mut App,
    request: SoundRequest,
) -> Result<VoiceId, PlaybackError> {
    app.world_mut()
        .run_system_once_with(
            |In(request): In<SoundRequest>,
             mut audio: AudioPlayback<'_, '_>| audio.play(request),
            request,
        )
        .expect("playback system ran")
}

/// Only successful music requests replace the existing track and ambient loops remain independent.
#[test]
fn music_replacement_and_stops_are_scoped() {
    let (mut app, clip) = setup();
    let request = |bus| {
        SoundRequest::builder()
            .source(clip.clone())
            .bus(bus)
            .looping(true)
            .build()
    };
    let ambient = play(&mut app, request(SoundBus::Ambient)).unwrap();
    let first = play(&mut app, request(SoundBus::Music)).unwrap();
    let missing = SoundRequest::builder()
        .source("test:missing".parse::<ResourceLocation>().unwrap())
        .bus(SoundBus::Music)
        .build();
    assert!(matches!(
        play(&mut app, missing),
        Err(PlaybackError::UnknownEvent(_))
    ));
    let mut invalid = request(SoundBus::Music);
    invalid.pitch = f32::NAN;
    assert!(matches!(
        play(&mut app, invalid),
        Err(PlaybackError::InvalidParameters)
    ));
    assert!(
        app.world()
            .get::<PlaybackSettings>(first.entity())
            .is_some()
    );
    let next = play(&mut app, request(SoundBus::Music)).unwrap();
    assert!(app.world().get_entity(first.entity()).is_err());
    app.world_mut()
        .run_system_once(move |mut audio: AudioPlayback<'_, '_>| {
            audio.stop(first);
            audio.stop_music();
        })
        .unwrap();
    assert!(app.world().get_entity(next.entity()).is_err());
    assert!(
        app.world()
            .get::<PlaybackSettings>(ambient.entity())
            .is_some()
    );
    app.world_mut()
        .resource_mut::<NextState<GameState>>()
        .set(GameState::Title);
    app.update();
    assert!(app.world().get_entity(ambient.entity()).is_err());
}

/// An emitter retains its requested position and original gain across a mixer change.
#[test]
fn spatial_gain_and_emitter_lifetime() {
    let (mut app, clip) = setup();
    let owner = app.world_mut().spawn(Transform::from_xyz(1., 2., 3.)).id();
    let request = SoundRequest::builder()
        .source(clip.clone())
        .position(SoundPosition::Attached(owner))
        .volume(0.5)
        .pitch(1.5)
        .build();
    let id = play(&mut app, request.clone()).unwrap().entity();
    assert_eq!(app.world().get::<ChildOf>(id).unwrap().parent(), owner);
    let mix = SoundMix::builder().effects(0.5).master(0.5).build();
    app.world_mut().insert_resource(mix);
    app.update();
    let settings = app.world().get::<PlaybackSettings>(id).unwrap();
    assert!(!settings.spatial, "HRTF already produces stereo");
    assert!(matches!(settings.mode, bevy::audio::PlaybackMode::Despawn));
    assert!((settings.volume.to_linear() - 0.125).abs() < 1e-6);
    assert!(
        (settings.speed - 1.).abs() < 1e-6,
        "pitch is applied before the ear filters"
    );
    app.world_mut().despawn(owner);
    assert!(app.world().get_entity(id).is_err());
    assert!(matches!(
        play(&mut app, request),
        Err(PlaybackError::MissingEmitter(_))
    ));
    let point = Vec3::new(-2., 3., 4.);
    let fixed = play(
        &mut app,
        SoundRequest::builder()
            .source(clip)
            .position(SoundPosition::World(point))
            .build(),
    )
    .unwrap()
    .entity();
    assert_eq!(
        app.world().get::<Transform>(fixed).unwrap().translation,
        point
    );
}

/// Environmental changes only update the existing voice, never its underlying bus gain.
#[test]
fn ambient_volume_combines_with_mix_and_mutes_invalid_input() {
    let (mut app, clip) = setup();
    let looped = SoundRequest::builder()
        .source(clip)
        .bus(SoundBus::Ambient)
        .volume(0.2)
        .looping(true)
        .build();
    let id = play(&mut app, looped).unwrap().entity();
    app.insert_resource(SoundMix::builder().ambient(0.4).master(0.5).build());
    // Keep the silent backend's cleanup from consuming the voice between checks.
    for (level, expected) in [(0.75, 0.15), (0.2, 0.04), (f32::NAN, 0.)] {
        app.world_mut().entity_mut(id).insert(VoiceVolume(level));
        app.world_mut().run_schedule(PostUpdate);
        let gain = app
            .world()
            .get::<PlaybackSettings>(id)
            .unwrap()
            .volume
            .to_linear();
        assert!((gain - expected).abs() < 1e-6);
    }
}

/// Unavailable devices release looping voices and stale clip handles fail before spawning.
#[test]
fn unavailable_output_releases_voices() {
    let (mut app, clip) = setup();
    let request = SoundRequest::builder()
        .source(clip.clone())
        .looping(true)
        .build();
    let id = play(&mut app, request.clone()).unwrap().entity();
    assert!(matches!(
        app.world().get::<PlaybackSettings>(id).unwrap().mode,
        bevy::audio::PlaybackMode::Despawn
    ));
    app.update();
    app.update();
    assert!(app.world().get_entity(id).is_err());
    app.world_mut()
        .resource_mut::<Assets<AudioSource>>()
        .remove(clip.handle().id());
    assert!(matches!(
        play(&mut app, request),
        Err(PlaybackError::MissingClip)
    ));
}

/// Native Bevy spatial players sharing the public listener still pan to the visible side.
#[test]
fn listener_pans_to_the_visible_side() {
    use rodio::{buffer::SamplesBuffer, source::Spatial};
    use std::num::{NonZeroU16, NonZeroU32};
    use voxel_audio::GAME_LISTENER;

    for distance in [0.05, 1., 8.] {
        for x in [-distance, distance] {
            let tone = SamplesBuffer::new(
                NonZeroU16::MIN,
                NonZeroU32::new(48_000).unwrap(),
                vec![1.; 8],
            );
            let mut stereo = Spatial::new(
                tone,
                [x, 0., 0.],
                GAME_LISTENER.left_ear_offset.to_array(),
                GAME_LISTENER.right_ear_offset.to_array(),
            );
            let left = stereo.next().unwrap();
            let right = stereo.next().unwrap();
            assert!(
                (right - left) * x > 0.,
                "at x={x} left={left}, right={right}"
            );
        }
    }
}

/// Pending and attached voices share one linear mix; only the sink includes GlobalVolume.
#[test]
fn live_mix_keeps_each_bus_and_voice_across_mute() {
    use bevy::audio::{AudioSinkPlayback, Volume};

    let (mut app, clip) = setup();
    app.insert_resource(GlobalVolume::new(Volume::Linear(0.5)));
    let voices =
        [SoundBus::Ambient, SoundBus::Effects, SoundBus::Music].map(|bus| {
            let request = SoundRequest::builder()
                .source(clip.clone())
                .bus(bus)
                .looping(true)
                .volume(0.8)
                .build();
            play(&mut app, request).unwrap().entity()
        });
    let world = app.world_mut();
    for (attached, master) in
        [(false, 0.5), (true, 0.5), (true, 0.), (true, 0.5)]
    {
        for entity in voices {
            if attached && world.get::<AudioSink>(entity).is_none() {
                // A real Rodio player exposes the sink gain without opening a system device.
                world
                    .entity_mut(entity)
                    .insert(AudioSink::new(rodio::Player::new().0));
            }
        }
        world.insert_resource(
            SoundMix::builder()
                .master(master)
                .ambient(0.4)
                .effects(0.6)
                .music(0.25)
                .build(),
        );
        world.run_schedule(PostUpdate);
        for (entity, group) in voices.into_iter().zip([0.4, 0.6, 0.25]) {
            let expected = master * group * 0.8;
            let pending = world.get::<PlaybackSettings>(entity).unwrap();
            assert!((pending.volume.to_linear() - expected).abs() < 1e-6);
            if attached {
                let sink = world.get::<AudioSink>(entity).unwrap();
                assert!(
                    (sink.volume().to_linear() - expected * 0.5).abs() < 1e-6
                );
            }
        }
    }
}
