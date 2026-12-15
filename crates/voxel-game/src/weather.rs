//! Turn the current camera's atmosphere into continuous, sheltered ambience.
use bevy::prelude::*;
use voxel_audio::{
    AudioPlayback, SoundBus, SoundPosition, SoundRequest, VoiceId, VoiceVolume,
};
use voxel_core::{
    DayTime, GameState, Lightning, ResourceLocation, WeatherGrid,
};
use voxel_render::{CameraEnvironment, RenderSet, SkyFrame, WeatherFrame};

pub(super) struct WeatherAudioPlugin;

impl Plugin for WeatherAudioPlugin {
    /// Reset per-world voices along with the game mixer and schedule before spatialization.
    fn build(&self, app: &mut App) {
        app.add_systems(
            PostUpdate,
            WeatherAudio::listen
                .after(RenderSet::Weather)
                .before(voxel_audio::MixVoices)
                .run_if(in_state(GameState::InGame)),
        );
    }
}

/// A roof and the camera's eased cave depth can overlap. Keep both so water,
/// wind and thunder can respond differently to the same listener position.
pub(super) enum ListenerCover {
    Underwater,
    Sheltered { cave: f32 },
    Cave(f32),
    Exposed,
}

impl ListenerCover {
    /// Submersion overrides cover, even while the cave transition is still settling.
    pub(super) fn new(frame: &WeatherFrame, env: &CameraEnvironment) -> Self {
        let cave = env.cave.clamp(0., 1.);
        if env.underwater {
            Self::Underwater
        } else if !frame.exposed {
            Self::Sheltered { cave }
        } else if cave > 0. {
            Self::Cave(cave)
        } else {
            Self::Exposed
        }
    }
}

/// A failed or unavailable output is attempted only once per world.
#[derive(Default)]
enum Loop {
    #[default]
    Dormant,
    Active(VoiceId),
    Unavailable,
}

/// A return stroke reuses the same event. Retain it long enough to avoid a
/// second sound even when the listener is next to the channel.
struct Thunder {
    bolt: Lightning,
    heard: bool,
}

impl Thunder {
    const SPEED: f32 = 343.;
    // Shelter affects the received volume, never the distance-based pitch or delay.
    const UNDERWATER_GAIN: f32 = 0.08;
    const SHELTERED_GAIN: f32 = 0.47;
    const CHANNEL_HEIGHT: f32 = 60.;
    const PEAK_GAIN: f32 = 0.83;
    const HALF_GAIN_DISTANCE: f32 = 620.;
    const BASE_PITCH: f32 = 0.88;
    const PITCH_RANGE: f32 = 0.22;

    /// Resolve propagation from the same absolute tick as the flash. The
    /// distributed rumble decays over hundreds of blocks, independently of HRTF.
    fn arrival(&mut self, now: f64, eye: Vec3) -> Option<(Vec3, f32)> {
        if self.heard {
            return None;
        }
        let point = IVec2::from_array(self.bolt.point).as_dvec2();
        let offset = (point - eye.xz().as_dvec2()).as_vec2();
        let distance = offset.length();
        let age = (now - self.bolt.tick as f64) / f64::from(DayTime::TPS);
        if age < f64::from(distance / Self::SPEED) {
            return None;
        }
        self.heard = true;
        let direction = Vec3::new(offset.x, Self::CHANNEL_HEIGHT, offset.y);
        let gain = Self::PEAK_GAIN
            / (1. + (distance / Self::HALF_GAIN_DISTANCE).powi(2));
        Some((direction, gain))
    }
}

#[derive(Default)]
struct WeatherAudio {
    loops: [Loop; 2],
    strikes: Vec<Thunder>,
}

/// Weather and observer state sampled together before mixing the next audio frame.
#[derive(bevy::ecs::system::SystemParam, typed_builder::TypedBuilder)]
struct Listener<'w, 's> {
    game: Res<'w, State<GameState>>,
    frame: Res<'w, WeatherFrame>,
    sky: Res<'w, SkyFrame>,
    time: Res<'w, Time<Virtual>>,
    cameras: Query<
        'w,
        's,
        (
            &'static Camera,
            &'static voxel_render::CameraPose,
            &'static CameraEnvironment,
        ),
    >,
}

impl WeatherAudio {
    // Wind and rain share a response to shelter but have independent source levels.
    const UNDERWATER_GAIN: f32 = 0.025;
    const SHELTERED_GAIN: f32 = 0.28;
    const FULL_GUST_SPEED: f32 = 26.;
    const BASE_WIND_GAIN: f32 = 0.085;
    const GUST_GAIN: f32 = 0.68;
    const RAIN_GAIN: f32 = 0.35;
    const FADE_RATE: f32 = 3.8;
    const STOP_THRESHOLD: f32 = 0.0005;
    const START_THRESHOLD: f32 = 0.002;

    /// Return wind, rain and thunder gains for the same camera observation.
    fn levels(frame: &WeatherFrame, env: &CameraEnvironment) -> [f32; 3] {
        // Cave depth compounds roof loss for the loops. Thunder only responds
        // to the roof and submersion, retaining its own distance falloff.
        let (exterior, thunder) = match ListenerCover::new(frame, env) {
            ListenerCover::Underwater => {
                (Self::UNDERWATER_GAIN, Thunder::UNDERWATER_GAIN)
            },
            ListenerCover::Sheltered { cave } => {
                ((1. - cave) * Self::SHELTERED_GAIN, Thunder::SHELTERED_GAIN)
            },
            ListenerCover::Cave(cave) => (1. - cave, 1.),
            ListenerCover::Exposed => (1., 1.),
        };
        let gust =
            (frame.air.wind.length() / Self::FULL_GUST_SPEED).clamp(0., 1.);
        let wind =
            exterior * (Self::BASE_WIND_GAIN + Self::GUST_GAIN * gust.sqrt());
        let rain = if frame.snowy {
            0.
        } else {
            exterior * frame.air.rain.sqrt() * Self::RAIN_GAIN
        };
        [wind, rain, thunder]
    }

    /// Interpolate live voice gains instead of retriggering a clip at each weather packet.
    fn listen(
        mut state: Local<'_, Self>,
        listener: Listener<'_, '_>,
        mut volume: Query<'_, '_, &mut VoiceVolume>,
        mut audio: AudioPlayback<'_, '_>,
    ) {
        let Listener {
            game,
            frame,
            sky,
            time,
            cameras,
        } = listener;
        if game.is_changed() {
            *state = Self::default();
        }
        let Some((_, camera, env)) =
            cameras.iter().find(|(camera, _, _)| camera.is_active)
        else {
            return;
        };
        let fade = 1. - (-time.delta_secs() * Self::FADE_RATE).exp();
        let [wind, rain, thunder] = Self::levels(&frame, env);
        // Only the two continuous tracks fade; strikes use the gain at arrival.
        let loops = [
            ("horizon:ambient.wind", wind),
            ("horizon:ambient.rain", rain),
        ];
        for (track, (name, wanted)) in state.loops.iter_mut().zip(loops) {
            match *track {
                Loop::Active(id) => {
                    // The mixer discards voices that have no audio device. Do
                    // not retry continuously while the camera remains in rain.
                    let Ok(mut level) = volume.get_mut(id.entity()) else {
                        *track = Loop::Unavailable;
                        continue;
                    };
                    let value = level.0 + (wanted - level.0) * fade;
                    if value <= Self::STOP_THRESHOLD
                        && wanted <= Self::STOP_THRESHOLD
                    {
                        audio.stop(id);
                        *track = Loop::Dormant;
                    } else {
                        level.set_if_neq(VoiceVolume(value));
                    }
                },
                Loop::Dormant if wanted > Self::START_THRESHOLD => {
                    let request = SoundRequest::builder()
                        .source(
                            name.parse::<ResourceLocation>()
                                .expect("weather event id"),
                        )
                        .bus(SoundBus::Ambient)
                        .looping(true)
                        .volume(wanted * fade)
                        .build();
                    *track = match audio.play(request) {
                        Ok(id) => Loop::Active(id),
                        Err(error) => {
                            tracing::warn!(
                                "weather loop {name} unavailable: {error}"
                            );
                            Loop::Unavailable
                        },
                    };
                },
                _ => {},
            }
        }
        let now = sky.ticks();
        if let Some(bolt) = frame.bolt
            && !state.strikes.iter().any(|strike| strike.bolt == bolt)
        {
            state.strikes.push(Thunder { bolt, heard: false });
        }
        // Round up the travel time from the observer's furthest visible stroke.
        let lifetime = (WeatherGrid::STRIKE_RADIUS / Thunder::SPEED).ceil();
        state.strikes.retain(|strike| {
            (0.0..f64::from(lifetime) * f64::from(DayTime::TPS))
                .contains(&(now - strike.bolt.tick as f64))
        });
        for strike in &mut state.strikes {
            if let Some((direction, gain)) =
                strike.arrival(now, camera.translation)
            {
                let request = SoundRequest::builder()
                    .source(
                        "horizon:ambient.thunder"
                            .parse::<ResourceLocation>()
                            .expect("thunder event id"),
                    )
                    .bus(SoundBus::Ambient)
                    .position(SoundPosition::Direction(direction))
                    .volume(gain * thunder)
                    .pitch(Thunder::BASE_PITCH + gain * Thunder::PITCH_RANGE)
                    .build();
                if let Err(error) = audio.play(request) {
                    tracing::warn!(
                        "cannot play thunder from {:?}: {error}",
                        strike.bolt.point
                    );
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Crossing into a shelter or water attenuates ambience, and snow removes rain hiss.
    #[test]
    fn weather_respects_the_cameras_cover() {
        let mut frame = WeatherFrame::builder()
            .air(voxel_core::WeatherKind::Storm.into())
            .exposed(true)
            .snowy(false)
            .drift(Vec2::ZERO)
            .flash(0.)
            .build();
        let mut env = CameraEnvironment::default();
        let exposed = WeatherAudio::levels(&frame, &env);
        frame.exposed = false;
        let indoor = WeatherAudio::levels(&frame, &env);
        env.underwater = true;
        let below = WeatherAudio::levels(&frame, &env);
        for i in 0..2 {
            assert!(exposed[i] > indoor[i] && indoor[i] > below[i]);
        }
        frame.snowy = true;
        assert_eq!(WeatherAudio::levels(&frame, &env)[1], 0.);
    }

    /// Pin the original gains when cave depth, roof cover and submersion overlap.
    #[test]
    fn weather_gains_match_overlapping_cover() {
        let mut frame = WeatherFrame::builder()
            .air(voxel_core::WeatherKind::Storm.into())
            .exposed(true)
            .snowy(false)
            .drift(Vec2::ZERO)
            .flash(0.)
            .build();
        let gust = (frame.air.wind.length() / 26.).clamp(0., 1.);
        for (exposed, underwater, cave, exterior, thunder) in [
            (true, false, 0., 1., 1.),
            (false, false, 0., 0.28, 0.47),
            (true, false, 0.25, 0.75, 1.),
            (false, false, 0.25, 0.75 * 0.28, 0.47),
            (false, false, -0.25, 0.28, 0.47),
            (true, false, 1.25, 0., 1.),
            (false, false, 1., 0., 0.47),
            (true, true, 0., 0.025, 0.08),
            (false, true, 1., 0.025, 0.08),
        ] {
            frame.exposed = exposed;
            let env = CameraEnvironment::builder()
                .underwater(underwater)
                .cave(cave)
                .build();
            let wind = exterior * (0.085 + 0.68 * gust.sqrt());
            let rain = exterior * frame.air.rain.sqrt() * 0.35;
            assert_eq!(
                WeatherAudio::levels(&frame, &env),
                [wind, rain, thunder]
            );
        }
    }

    /// Delays survive the end of a flash. A paused clock never retriggers thunder.
    #[test]
    fn thunder_follows_the_bolt_once() {
        let mut strike = Thunder {
            bolt: Lightning {
                tick: 120,
                point: [-343, 0],
            },
            heard: false,
        };
        assert!(strike.arrival(149.9, Vec3::ZERO).is_none());
        let (direction, gain) =
            strike.arrival(150., Vec3::ZERO).expect("one second");
        assert!(direction.x < 0. && gain > 0.);
        assert!(strike.arrival(150., Vec3::ZERO).is_none());
        assert!(strike.arrival(220., Vec3::ZERO).is_none());
    }
}
