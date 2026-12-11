//! An eight-second, windowless audition of the shipped sound events through the production mixer.

mod headphones;

use std::time::Duration;

use bevy::app::ScheduleRunnerPlugin;
use bevy::audio::AudioPlugin;
use bevy::image::{CompressedImageFormats, ImageLoader, ImagePlugin};
use bevy::prelude::*;
use bevy::render::storage::ShaderBuffer;
use bevy::state::app::StatesPlugin;
use bevy::transform::TransformPlugin;
use voxel_assets::VoxelAssetsPlugin;
use voxel_audio::{
    AudioPlayback, SoundBus, SoundMix, SoundPosition, SoundRequest, VoiceId,
    VoxelAudioPlugin,
};
use voxel_block::ResourceLocation;
use voxel_state::GameState;

/// Loads the real content pack without a GPU, window or saved settings.
fn main() -> AppExit {
    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins.set(ScheduleRunnerPlugin::run_loop(
            Duration::from_secs_f64(1. / 60.),
        )),
        bevy::log::LogPlugin {
            filter: format!("{},sofar=warn", bevy::log::DEFAULT_FILTER),
            ..default()
        },
        AssetPlugin {
            file_path: concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets")
                .into(),
            ..default()
        },
        TransformPlugin,
        ImagePlugin::default(),
        AudioPlugin::default(),
        StatesPlugin,
        VoxelAssetsPlugin,
        VoxelAudioPlugin,
    ))
    .init_asset::<ShaderBuffer>()
    .register_asset_loader(ImageLoader::new(CompressedImageFormats::empty()))
    .add_systems(Startup, |mut commands: Commands<'_, '_>| {
        commands.spawn(voxel_audio::GAME_LISTENER);
    });
    if std::env::args().any(|arg| arg == "--hrtf") {
        headphones::Headphones::install(&mut app);
    } else {
        app.init_resource::<Audition>().add_systems(
            Update,
            Audition::advance.run_if(in_state(GameState::InGame)),
        );
    }
    app.run()
}

/// Playback timeline measured from the end of content loading.
#[derive(Default, Resource)]
struct Audition {
    start: Option<Duration>,
    step: usize,
    wind: Option<VoiceId>,
}

impl Audition {
    /// Plays independent spatial effects, an ambient loop and music, then changes the mix and stops each loop.
    fn advance(
        mut audition: ResMut<'_, Self>,
        time: Res<'_, Time<Real>>,
        mut audio: AudioPlayback<'_, '_>,
        mut exit: MessageWriter<'_, AppExit>,
        sinks: Query<'_, '_, (), With<AudioSink>>,
        mut commands: Commands<'_, '_>,
    ) {
        let now = time.elapsed();
        let elapsed = now.saturating_sub(*audition.start.get_or_insert(now));
        let times = [0., 0.8, 1.6, 2.8, 4.8, 6.4, 7.4, 8.];
        if times
            .get(audition.step)
            .is_none_or(|at| elapsed.as_secs_f32() < *at)
        {
            return;
        }
        let step = audition.step;
        audition.step += 1;
        let (name, bus, position, looping) = match step {
            0 | 1 => {
                let x = if step == 0 { -1. } else { 1. };
                (
                    "horizon:ui.chime",
                    SoundBus::Effects,
                    SoundPosition::World(Vec3::X * x),
                    false,
                )
            },
            2 => (
                "horizon:ambient.wind",
                SoundBus::Ambient,
                SoundPosition::Listener,
                true,
            ),
            3 => (
                "horizon:music.dusk",
                SoundBus::Music,
                SoundPosition::Listener,
                true,
            ),
            4 => {
                // Both loops must have reached the backend before testing the live fader.
                if sinks.iter().count() != 2 {
                    tracing::error!(
                        "expected active wind and music; check the selected audio device"
                    );
                    exit.write(AppExit::error());
                    return;
                }
                tracing::info!("lowering the music fader");
                commands.queue(|world: &mut World| {
                    world.resource_mut::<SoundMix>().music = 0.25
                });
                return;
            },
            5 => {
                tracing::info!("stopping music");
                audio.stop_music();
                return;
            },
            6 => {
                tracing::info!("stopping wind");
                if let Some(id) = audition.wind.take() {
                    audio.stop(id);
                }
                return;
            },
            _ => {
                exit.write(AppExit::Success);
                return;
            },
        };
        tracing::info!("playing {name} on {bus:?} at {position:?}");
        let id = name
            .parse::<ResourceLocation>()
            .expect("valid demo event id");
        match audio.play(
            SoundRequest::builder()
                .source(id)
                .bus(bus)
                .position(position)
                .looping(looping)
                .build(),
        ) {
            Ok(id) if bus == SoundBus::Ambient => audition.wind = Some(id),
            Ok(_) => {},
            Err(error) => {
                tracing::error!("soundcheck failed: {error}");
                exit.write(AppExit::error());
            },
        }
    }
}
