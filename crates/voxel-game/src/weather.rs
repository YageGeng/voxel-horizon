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
        let direction = Vec3::new(offset.x, 60., offset.y);
        let gain = 0.83 / (1. + (distance / 620.).powi(2));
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
    /// Damp the outdoor mix under cover and suppress rain hiss in a snowstorm.
    fn levels(frame: &WeatherFrame, env: &CameraEnvironment) -> [f32; 2] {
        let exterior = if env.underwater {
            0.025
        } else {
            (1. - env.cave).clamp(0., 1.)
                * if frame.exposed { 1. } else { 0.28 }
        };
        let gust = (frame.air.wind.length() / 26.).clamp(0., 1.);
        let wind = exterior * (0.085 + 0.68 * gust.sqrt());
        let rain = if frame.snowy {
            0.
        } else {
            exterior * frame.air.rain.sqrt() * 0.35
        };
        [wind, rain]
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
        let fade = 1. - (-time.delta_secs() * 3.8).exp();
        let levels = Self::levels(&frame, env);
        let names = ["horizon:ambient.wind", "horizon:ambient.rain"];
        for ((track, name), wanted) in
            state.loops.iter_mut().zip(names).zip(levels)
        {
            match *track {
                Loop::Active(id) => {
                    // The mixer discards voices that have no audio device. Do
                    // not retry continuously while the camera remains in rain.
                    let Ok(mut level) = volume.get_mut(id.entity()) else {
                        *track = Loop::Unavailable;
                        continue;
                    };
                    let value = level.0 + (wanted - level.0) * fade;
                    if value <= 0.0005 && wanted <= 0.0005 {
                        audio.stop(id);
                        *track = Loop::Dormant;
                    } else {
                        level.set_if_neq(VoiceVolume(value));
                    }
                },
                Loop::Dormant if wanted > 0.002 => {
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
                let damping = if env.underwater {
                    0.08
                } else if frame.exposed {
                    1.
                } else {
                    0.47
                };
                let request = SoundRequest::builder()
                    .source(
                        "horizon:ambient.thunder"
                            .parse::<ResourceLocation>()
                            .expect("thunder event id"),
                    )
                    .bus(SoundBus::Ambient)
                    .position(SoundPosition::Direction(direction))
                    .volume(gain * damping)
                    .pitch(0.88 + gain * 0.22)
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
