//! A looping broadband shaker exposes front/back and elevation cues on headphones.

use std::sync::Arc;
use std::time::Duration;

use bevy::prelude::*;
use voxel_assets::SoundClip;
use voxel_audio::{AudioPlayback, SoundPosition, SoundRequest};
use voxel_state::GameState;

/// The last presented direction and the start of the audible sequence.
#[derive(Resource)]
pub(super) struct Headphones {
    start: Option<Duration>,
    step: usize,
    clip: SoundClip,
}

impl FromWorld for Headphones {
    /// Registers the repeatable, broadband probe before playback starts.
    fn from_world(world: &mut World) -> Self {
        let clip = SoundClip::from_bytes(
            Arc::from(&include_bytes!("shaker.ogg")[..]),
            &mut world.resource_mut::<Assets<AudioSource>>(),
        )
        .expect("bundled shaker is valid Vorbis");
        Self {
            start: None,
            step: 0,
            clip,
        }
    }
}

/// Only the demonstration emitter moves; the listener turns during the last second.
#[derive(Component)]
struct Shaker;

type AuditionActors = Or<(With<Shaker>, With<SpatialListener>)>;

impl Headphones {
    /// Registers the original probe clip and the audition after pack loading.
    pub(super) fn install(app: &mut App) {
        app.init_resource::<Self>()
            .add_systems(OnEnter(GameState::InGame), Self::start)
            .add_systems(
                Update,
                Self::advance.run_if(in_state(GameState::InGame)),
            );
    }

    /// Starts one attached loop, exercising the same request path used by moving entities.
    fn start(
        mut commands: Commands<'_, '_>,
        demo: Res<'_, Self>,
        mut audio: AudioPlayback<'_, '_>,
    ) {
        let emitter = commands
            .spawn((Shaker, Transform::from_translation(Vec3::NEG_X)))
            .id();
        audio
            .play(
                SoundRequest::builder()
                    .source(demo.clip.clone())
                    .position(SoundPosition::Attached(emitter))
                    .looping(true)
                    .build(),
            )
            .expect("soundcheck emitter and clip are loaded");
    }

    /// Moves the emitter once per second and turns the camera while the final emitter stays put.
    fn advance(
        mut demo: ResMut<'_, Self>,
        time: Res<'_, Time<Real>>,
        mut scene: Query<'_, '_, (&mut Transform, Has<Shaker>), AuditionActors>,
        sinks: Query<'_, '_, (), With<AudioSink>>,
        mut exit: MessageWriter<'_, AppExit>,
    ) {
        let now = time.elapsed();
        let elapsed = now.saturating_sub(*demo.start.get_or_insert(now));
        if elapsed.as_secs_f32() < demo.step as f32 {
            return;
        }
        let positions = [
            ("left", Vec3::NEG_X),
            ("right", Vec3::X),
            ("front", Vec3::NEG_Z),
            ("back", Vec3::Z),
            ("above", Vec3::Y),
            ("below and in front", Vec3::new(0., -0.64, -0.77)),
            ("right", Vec3::X),
            ("left after turning 180 degrees", Vec3::X),
        ];
        if demo.step > 0 && sinks.is_empty() {
            tracing::error!("headphone audition lost its output sink");
            exit.write(AppExit::error());
            return;
        }
        let Some(&(label, position)) = positions.get(demo.step) else {
            exit.write(AppExit::Success);
            return;
        };
        tracing::info!("headphone shaker: {label}");
        for (mut transform, is_emitter) in &mut scene {
            if is_emitter {
                transform.translation = position.normalize();
            } else if demo.step == positions.len() - 1 {
                transform.rotation =
                    Quat::from_rotation_y(std::f32::consts::PI);
            }
        }
        demo.step += 1;
    }
}
