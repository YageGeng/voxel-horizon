//! Game audio shared by interface effects, world emitters, ambience and background music.

mod binaural;
mod playback;
mod source;

use bevy::audio::{AddAudioSource, AudioPlugin};
use bevy::prelude::*;
use voxel_assets::SoundBank;
use voxel_core::GameState;

// Allow custom sinks to read the same typed AudioPlayer assets as Bevy's device backend.
pub use binaural::{BinauralSound, BinauralStream, VoiceLowPass};
pub use playback::{
    AudioPlayback, PlaybackError, SoundBus, SoundMix, SoundPosition,
    SoundRequest, SoundSource, VoiceId, VoiceVolume,
};
use playback::{MusicTrack, Voice};
pub use source::{DryCursor, DrySound};

/// HRTF uses the camera transform. These 20 cm control points also keep native Rodio 0.22
/// panning aligned with the screen for callers that use a plain Bevy spatial player.
pub const GAME_LISTENER: SpatialListener = SpatialListener {
    left_ear_offset: Vec3::new(0.1, 0., 0.),
    right_ear_offset: Vec3::new(-0.1, 0., 0.),
};

/// Schedule live audio automation before the mixer updates device gains.
#[derive(SystemSet, Debug, Hash, PartialEq, Eq, Clone, Copy)]
pub struct MixVoices;

/// Installs the game mixer over Bevy's audio backend. Content-only apps can omit it.
pub struct VoxelAudioPlugin;

impl Plugin for VoxelAudioPlugin {
    /// Installs voice lifecycle and volume updates; effects belonging to a world stop on exit.
    fn build(&self, app: &mut App) {
        app.init_resource::<binaural::HrtfProfile>()
            .add_systems(
                PostUpdate,
                binaural::HrtfProfile::sync
                    .after(bevy::transform::TransformSystems::Propagate),
            )
            .init_resource::<SoundMix>()
            .init_resource::<SoundBank>()
            .init_resource::<MusicTrack>()
            .add_systems(
                PostUpdate,
                Voice::remix
                    .in_set(MixVoices)
                    .before(bevy::transform::TransformSystems::Propagate)
                    .run_if(
                        resource_changed::<SoundMix>
                            .or_eager(
                                resource_exists_and_changed::<GlobalVolume>,
                            )
                            .or_eager(any_match_filter::<Changed<VoiceVolume>>),
                    ),
            )
            .add_systems(Last, Voice::confirm_output)
            .add_systems(OnExit(GameState::InGame), Voice::stop_all)
            .add_observer(MusicTrack::removed);
    }

    /// Registers each playback system after all plugins have built, in either backend installation order.
    fn finish(&self, app: &mut App) {
        if app.is_plugin_added::<AudioPlugin>() {
            app.add_audio_source::<source::DrySound>()
                .add_audio_source::<binaural::BinauralSound>();
        } else {
            // Headless worlds can still create and inspect voices without opening a device.
            app.init_asset::<source::DrySound>()
                .init_asset::<binaural::BinauralSound>();
        }
    }
}
