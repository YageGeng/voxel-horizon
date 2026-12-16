//! Client-only spatial water ambience. The mixer owns all live voices and tears them down on exit.
mod survey;

use std::collections::HashSet;

use bevy::{ecs::system::SystemParam, prelude::*};
use voxel_audio::{
    AudioPlayback, MixVoices, SoundBus, SoundPosition, SoundRequest, VoiceId,
    VoiceLowPass, VoiceVolume,
};
use voxel_core::{GameState, ResourceLocation};
use voxel_render::{CameraEnvironment, CameraPose, RenderSet, WeatherFrame};

use crate::weather::ListenerCover;
use survey::{Cue, Emitter, Site, SoundField, WaterScene};

/// Mix accepted water meshes for a client with the game audio and weather resources.
pub struct WaterAudioPlugin;

impl Plugin for WaterAudioPlugin {
    /// Follow the same active camera and shelter sample as wind and rain.
    fn build(&self, app: &mut App) {
        app.add_systems(
            PostUpdate,
            WaterAudio::listen
                .after(RenderSet::Weather)
                .before(MixVoices)
                .run_if(in_state(GameState::InGame)),
        );
    }
}

impl Emitter {
    // An odd number of pitch steps keeps the middle variant at the original speed.
    const PITCH_VARIANTS: i64 = 19;
    const PITCH_STEP: f32 = 0.005;
    const TILE_WEIGHTS: [i64; 3] = [7, 3, 11];

    /// Start silent so the first frame cannot bypass the room filter. Nearby
    /// tiles play at slightly different speeds to avoid phase-locked copies.
    fn request(self) -> SoundRequest {
        // The linear combination may exceed i32 near the world's horizontal limits.
        let [x, y, z] = self.site.tile.map(i64::from);
        let [wx, wy, wz] = Self::TILE_WEIGHTS;
        let variant =
            (x * wx + y * wy + z * wz).rem_euclid(Self::PITCH_VARIANTS);
        let variation = variant as f32 - (Self::PITCH_VARIANTS / 2) as f32;
        SoundRequest::builder()
            .source(
                self.site
                    .cue
                    .event()
                    .parse::<ResourceLocation>()
                    .expect("water event id"),
            )
            .bus(SoundBus::Ambient)
            .position(SoundPosition::Area(self.point))
            .volume(0.)
            .pitch(1. + variation * Self::PITCH_STEP)
            .looping(true)
            .build()
    }
}

/// The weather observer resolves the camera pose before transform propagation.
#[derive(SystemParam)]
struct Listener<'w, 's> {
    frame: Res<'w, WeatherFrame>,
    time: Res<'w, Time<Virtual>>,
    cameras: Query<
        'w,
        's,
        (
            &'static Camera,
            &'static CameraPose,
            &'static CameraEnvironment,
        ),
    >,
}

impl Listener<'_, '_> {
    const UNDERWATER_GAIN: f32 = 0.23;
    const UNDERWATER_CUTOFF_HZ: f32 = 760.;
    const ROOF_COVER: f32 = 0.75;
    const COVER_ATTENUATION: f32 = 0.62;
    const MIN_CUTOFF_HZ: f32 = 2100.;
    const CUTOFF_SPAN_HZ: f32 = 18_000.;

    /// Submersion removes most spray hiss. Keep some nearby rushing water
    /// audible in a cave even when the outdoor wind is completely silent.
    fn damping(&self, env: &CameraEnvironment) -> (f32, VoiceLowPass) {
        // A roof sets a minimum cover for water without compounding the cave loss.
        let cover = match ListenerCover::new(&self.frame, env) {
            ListenerCover::Underwater => {
                return (
                    Self::UNDERWATER_GAIN,
                    VoiceLowPass::from_hz(Self::UNDERWATER_CUTOFF_HZ),
                );
            },
            ListenerCover::Sheltered { cave } => cave.max(Self::ROOF_COVER),
            ListenerCover::Cave(cave) => cave,
            ListenerCover::Exposed => return (1., VoiceLowPass::default()),
        };
        let hz =
            Self::CUTOFF_SPAN_HZ * (1. - cover).powi(2) + Self::MIN_CUTOFF_HZ;
        (
            1. - Self::COVER_ATTENUATION * cover,
            VoiceLowPass::from_hz(hz),
        )
    }
}

/// Existing and newly started voices share one listener position and power budget.
struct MixTargets<'a> {
    sources: &'a [Emitter],
    eye: Vec3,
    scale: f32,
}

impl<'a> MixTargets<'a> {
    const POWER_CAP: f32 = 0.70;

    /// Bound the combined power beside a wide cascade before applying the player's faders.
    fn new(sources: &'a [Emitter], eye: Vec3, gain: f32) -> Self {
        let power: f32 = sources.iter().map(|e| e.gain(eye).powi(2)).sum();
        let scale = gain * Self::POWER_CAP / power.sqrt().max(Self::POWER_CAP);
        Self {
            sources,
            eye,
            scale,
        }
    }
}

/// Components updated together while an existing spatial loop is audible.
type WaterVoices<'w, 's> = Query<
    'w,
    's,
    (
        &'static mut Transform,
        &'static mut VoiceVolume,
        &'static mut VoiceLowPass,
    ),
>;

/// At most two extra voices may finish fading while four new targets become audible.
#[derive(Default)]
struct WaterMix {
    active: Vec<(Site, VoiceId)>,
    unavailable: HashSet<Cue>,
}

impl WaterMix {
    const FADING_SLOTS: usize = 2;
    const LIMIT: usize = SoundField::LIMIT + Self::FADING_SLOTS;
    const FADE_RATE: f32 = 6.;
    const SILENCE_THRESHOLD: f32 = 0.0008;

    /// Move and fade playing loops before allocating slots to new arrivals.
    fn fade(
        &mut self,
        targets: &MixTargets<'_>,
        audio: &mut AudioPlayback<'_, '_>,
        mut voices: WaterVoices<'_, '_>,
        dt: f32,
        low_pass: VoiceLowPass,
    ) {
        let fade = 1. - (-dt * Self::FADE_RATE).exp();
        self.active.retain(|&(site, id)| {
            let Ok((mut transform, mut level, mut filter)) =
                voices.get_mut(id.entity())
            else {
                // The audio backend discarded this voice. Do not recreate it every frame.
                self.unavailable.insert(site.cue);
                return false;
            };
            let target = targets.sources.iter().find(|e| e.site == site);
            let wanted = target.map_or(0., |source| {
                let point = transform.translation.lerp(source.point, fade);
                if transform.translation != point {
                    transform.translation = point;
                }
                source.gain(targets.eye) * targets.scale
            });
            let gain = level.0 + (wanted - level.0) * fade;
            if target.is_none() && gain < Self::SILENCE_THRESHOLD {
                audio.stop(id);
                return false;
            }
            filter.set_if_neq(low_pass);
            level.set_if_neq(VoiceVolume(gain));
            true
        });
    }

    /// Keep matching loops alive across mesh revisions. The missing-device path
    /// suppresses future attempts for that layer until the next world.
    fn start(
        &mut self,
        targets: &MixTargets<'_>,
        audio: &mut AudioPlayback<'_, '_>,
    ) {
        for &source in targets.sources {
            if self.active.len() >= Self::LIMIT {
                break;
            }
            let site = source.site;
            if self.unavailable.contains(&site.cue)
                || self.active.iter().any(|(key, _)| *key == site)
            {
                continue;
            }
            match audio.play(source.request()) {
                Ok(id) => {
                    tracing::debug!(
                        "started {} at {} for listener {}, target gain {:.3}",
                        site.cue.event(),
                        source.point,
                        targets.eye,
                        source.gain(targets.eye) * targets.scale
                    );
                    self.active.push((site, id));
                },
                Err(error) => {
                    tracing::warn!(
                        "water loop {} unavailable: {error}",
                        site.cue.event()
                    );
                    self.unavailable.insert(site.cue);
                },
            }
        }
    }
}

/// Retained only for the current world; no simulation or server resources are mutated.
#[derive(Default)]
struct WaterAudio {
    remaining: f32,
    field: SoundField,
    mix: WaterMix,
}

impl WaterAudio {
    const SURVEY_INTERVAL_SECS: f32 = 0.2;

    /// Keep world queries off the frame path while moving the listener and
    /// interpolating both gain and position at the real presentation cadence.
    fn listen(
        mut state: Local<'_, Self>,
        game: Res<'_, State<GameState>>,
        scene: WaterScene<'_, '_>,
        listener: Listener<'_, '_>,
        mut audio: AudioPlayback<'_, '_>,
        voices: WaterVoices<'_, '_>,
    ) {
        if game.is_changed() {
            *state = Self::default();
        }
        let Self {
            remaining,
            field,
            mix,
        } = &mut *state;
        let dt = listener.time.delta_secs();
        let camera = listener
            .cameras
            .iter()
            .find(|(camera, _, _)| camera.is_active);
        let (eye, gain, low_pass) = if let Some((_, pose, env)) = camera {
            let eye = pose.translation;
            *remaining -= dt;
            if *remaining <= 0. {
                *remaining = Self::SURVEY_INTERVAL_SECS;
                scene.sample(eye, field);
                field.select(eye, &mix.unavailable);
            }
            let (gain, low_pass) = listener.damping(env);
            (eye, gain, low_pass)
        } else {
            // Release lost-camera loops; resurvey immediately after hand-over.
            *remaining = 0.;
            field.selected.clear();
            (Vec3::ZERO, 0., VoiceLowPass::default())
        };

        // Start new loops after fading so they remain silent for their first frame.
        let targets = MixTargets::new(&field.selected, eye, gain);
        mix.fade(&targets, &mut audio, voices, dt, low_pass);
        mix.start(&targets, &mut audio);
    }
}
