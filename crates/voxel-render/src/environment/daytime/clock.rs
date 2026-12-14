//! Predict presentation time without writing to the replicated world clock.
use bevy::prelude::*;
use bevy::render::extract_resource::ExtractResource;
use voxel_core::{DayTime, GameState};

use super::{DayTimeVisuals, sky_factor};

/// Time relative to the latest server sample, kept separate from simulation and saves.
pub(crate) struct SolarClock {
    sample: DayTime,
    offset: f64,
    rate: f64,
}

impl From<DayTime> for SolarClock {
    /// Start at the exact authoritative time on entry, pause or a time change.
    fn from(sample: DayTime) -> Self {
        Self {
            sample,
            offset: 0.,
            rate: 1.,
        }
    }
}

impl SolarClock {
    /// Predict between one-second packets. Rebase without changing the displayed
    /// time and absorb normal network jitter by varying speed at most ten percent.
    fn advance(&mut self, sample: DayTime, seconds: f64) {
        if !sample.advance
            || !self.sample.advance
            || sample.ticks < self.sample.ticks
        {
            *self = sample.into();
            return;
        }
        let step = 1. / f64::from(DayTime::TPS);
        self.offset += seconds / step * self.rate;
        if sample.ticks != self.sample.ticks {
            self.offset -= (sample.ticks - self.sample.ticks) as f64;
            self.sample = sample;
            let error = self.offset * step;
            // A deliberate skip needs an immediate change, not minutes of catch-up.
            if error.abs() > 2. {
                *self = sample.into();
            } else {
                self.rate = 1. - (error * 0.5).clamp(-0.1, 0.1);
            }
        }
    }
}

/// One sky sample shared by the main world and all extracted lighting passes.
#[derive(
    Resource,
    ExtractResource,
    Clone,
    Copy,
    Debug,
    PartialEq,
    typed_builder::TypedBuilder,
)]
#[extract_app(bevy::render::RenderApp)]
pub struct SkyFrame {
    day: u64,
    tick: f64,
    rotation: Quat,
    sky_factor: f32,
}

impl From<DayTime> for SkyFrame {
    /// Sample a fixed world time without extrapolation.
    fn from(day: DayTime) -> Self {
        Self::at(day.ticks, 0.)
    }
}

impl Default for SkyFrame {
    /// Match the initial world clock before the first frame is prepared.
    fn default() -> Self {
        DayTime::default().into()
    }
}

impl DayTimeVisuals for SkyFrame {
    /// Use the predicted phase for all continuous timeline tracks.
    fn tick_of_day(self) -> f64 {
        self.tick
    }

    /// A correction can straddle midnight before the next packet arrives.
    fn day_index(self) -> u64 {
        self.day
    }

    /// Ambient, water and particle light all depend on this same timeline track.
    fn sky_factor(self) -> f32 {
        self.sky_factor
    }

    /// Reuse the single orbit evaluation even in the extracted render world.
    fn sky_rotation(self) -> Quat {
        self.rotation
    }
}

impl SkyFrame {
    /// Continuous absolute ticks for weather interpolation across packet and day boundaries.
    pub fn ticks(self) -> f64 {
        self.day as f64 * DayTime::DAY as f64 + self.tick
    }

    /// Apply the offset to the local phase before sampling the solar orbit.
    fn at(ticks: u64, offset: f64) -> Self {
        let tick = ((ticks % DayTime::DAY) as f64 + offset)
            .rem_euclid(DayTime::DAY as f64);
        let rotation = Quat::from_rotation_z(super::orbit(tick));
        Self::builder()
            .day(
                ticks.saturating_add_signed(offset.floor() as i64)
                    / DayTime::DAY,
            )
            .tick(tick)
            .rotation(rotation)
            .sky_factor(sky_factor((rotation * Vec3::Y).y))
            .build()
    }

    /// Evaluate the sky once per moving frame, resetting prediction on world entry.
    pub(crate) fn update(
        day: Res<'_, DayTime>,
        time: Res<'_, Time<Virtual>>,
        state: Option<Res<'_, State<GameState>>>,
        mut clock: Local<'_, Option<SolarClock>>,
        mut sky: ResMut<'_, Self>,
    ) {
        // Offscreen scenes set an exact time but do not run the world clock.
        let Some(state) =
            state.filter(|state| *state.get() == GameState::InGame)
        else {
            if clock.take().is_some() || day.is_changed() {
                sky.set_if_neq(Self::from(*day));
            }
            return;
        };
        if let Some(current) = clock.as_mut().filter(|_| !state.is_changed()) {
            if current.sample == *day
                && (!day.advance || time.delta().is_zero())
            {
                return;
            }
            current.advance(*day, time.delta_secs_f64());
            sky.set_if_neq(Self::at(day.ticks, current.offset));
        } else {
            *clock = Some((*day).into());
            *sky = Self::at(day.ticks, 0.);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Daylight;
    use bevy::light::GlobalAmbientLight;

    /// The time at `ticks`, with the clock running.
    fn at(ticks: u64) -> DayTime {
        DayTime {
            ticks,
            advance: true,
        }
    }

    /// A sparse authoritative stream must still move the shadow caster every frame.
    #[test]
    fn sun_moves_between_packets_and_across_noon() {
        let mut app = App::new();
        app.insert_resource(State::new(GameState::InGame))
            .insert_resource(at(26_990))
            .init_resource::<Time<Virtual>>()
            .init_resource::<GlobalAmbientLight>()
            .init_resource::<SkyFrame>()
            .add_systems(Update, (SkyFrame::update, Daylight::light).chain());
        let sun = app.world_mut().spawn(DirectionalLight::default()).id();
        let direction = |app: &App| {
            app.world().get::<Transform>(sun).unwrap().back().as_vec3()
        };
        app.update();
        let mut previous = direction(&app);
        for frame in 1..=240 {
            let ticks = 26_990 + frame / 120 * 30;
            app.world_mut()
                .resource_mut::<DayTime>()
                .set_if_neq(at(ticks));
            app.world_mut()
                .resource_mut::<Time<Virtual>>()
                .advance_by(std::time::Duration::from_secs_f64(1. / 120.));
            app.update();
            let current = direction(&app);
            let step = previous.x - current.x;
            assert!(
                (0.000025..0.000034).contains(&step),
                "frame {frame}: {step}"
            );
            assert_eq!(*app.world().resource::<DayTime>(), at(ticks));
            previous = current;
        }
        assert!(
            previous.abs_diff_eq(at(27_050).sky_rotation() * Vec3::Y, 1e-6)
        );
        // Entering another world with a nearby time must discard the old prediction.
        app.world_mut()
            .insert_resource(State::new(GameState::InGame));
        app.world_mut().insert_resource(at(27_055));
        app.update();
        assert!(
            direction(&app)
                .abs_diff_eq(at(27_055).sky_rotation() * Vec3::Y, 1e-6)
        );
    }

    /// Delay corrections cannot reverse the sun, and explicit clock changes apply immediately.
    #[test]
    fn solar_motion_handles_jitter_pauses_and_time_skips() {
        let mut clock = SolarClock::from(at(53_990));
        clock.advance(at(53_990), 1.2);
        clock.advance(at(54_020), 0.);
        assert!((clock.offset - 6.).abs() < 1e-8);
        assert!(
            SkyFrame::at(54_020, clock.offset)
                .sky_rotation()
                .abs_diff_eq(at(26).sky_rotation(), 1e-6)
        );
        clock.advance(at(54_050), 0.8);
        assert!((0.9..=1.1).contains(&clock.rate));
        let mut stopped = at(54_050);
        stopped.advance = false;
        clock.advance(stopped, 5.);
        clock.advance(stopped, 1.);
        assert!(clock.offset.abs() < f64::EPSILON);
        for ticks in [54_050, 36000, 200] {
            clock.advance(at(ticks), 0.01);
            assert_eq!(clock.sample, at(ticks));
            assert!(clock.offset.abs() < f64::EPSILON);
        }
    }

    /// Fixed-time previews bypass prediction but must still update extracted effects.
    #[test]
    fn standalone_renderers_follow_explicit_time() {
        let mut app = App::new();
        app.init_resource::<Time<Virtual>>()
            .init_resource::<SkyFrame>()
            .insert_resource(at(27_000))
            .add_systems(Update, SkyFrame::update);
        app.update();
        assert!(app.world().resource::<SkyFrame>().shaft_strength() > 0.);
        app.world_mut().insert_resource(at(0));
        app.update();
        assert_eq!(app.world().resource::<SkyFrame>().shaft_strength(), 0.);
    }

    /// A network sample can lag the sunrise, sunset or day boundary by many frames.
    #[test]
    fn lighting_tracks_share_the_predicted_phase() {
        for (ticks, offset) in
            [(13_500, 3.), (40_500, 19.), (53_999, 2.), (54_000, -1.)]
        {
            let frame = SkyFrame::at(ticks, offset);
            let exact = at(ticks.saturating_add_signed(offset as i64));
            assert!(
                frame.sky_rotation().abs_diff_eq(exact.sky_rotation(), 1e-6)
            );
            assert_eq!(frame.moon_phase(), exact.moon_phase());
            assert_eq!(frame.star_brightness(), exact.star_brightness());
            assert_eq!(frame.mist(), exact.mist());
            assert_eq!(frame.shaft_strength(), exact.shaft_strength());
            assert_eq!(frame.night(), exact.night());
        }
        let twilight = SkyFrame::at(40_505, 0.5);
        assert!(twilight.night() > at(40_505).night());
        assert!(twilight.night() < at(40_506).night());
    }
}
