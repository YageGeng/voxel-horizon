//! Feed a smoothed elapsed time into Bevy's fixed-step accumulator. The runner
//! measures wall time independently of the deterministic physics step.

use crate::metrics::ServerTickMetrics;
use bevy::{
    prelude::*,
    time::{TimeSystems, TimeUpdateStrategy, time_system, update_virtual_time},
};
use voxel_core::DayTime;

/// Carry slow-frame debt across updates instead of feeding one large delta to physics.
#[derive(Resource)]
pub(crate) struct ServerClock {
    average: f64,
    debt: f64,
    reported_debt: f64,
}

impl Default for ServerClock {
    /// Seed the filter with one expected frame.
    fn default() -> Self {
        Self {
            average: DayTime::TICK.as_secs_f64(),
            debt: 0.,
            reported_debt: 0.,
        }
    }
}

impl ServerClock {
    const WEIGHT: f64 = 0.05;
    const CORRECTION: f64 = 0.05;
    const MAX_STEP: f64 = 0.2;

    /// Bracket Bevy's real-time sample inside its own set, before the fixed loop.
    pub(crate) fn install(app: &mut App) {
        // The clock can also be installed without the rest of the server plugin.
        app.init_resource::<Self>()
            .init_resource::<ServerTickMetrics>()
            .add_systems(
                First,
                (
                    Self::prepare.before(time_system),
                    Self::pace.after(time_system),
                )
                    .in_set(TimeSystems),
            );
    }

    /// Let the time plugin sample the wall clock once. Defer automatic virtual
    /// advancement until the exact raw interval is available to the filter.
    fn prepare(
        strategy: Res<'_, TimeUpdateStrategy>,
        mut simulation: ResMut<'_, Time<Virtual>>,
    ) {
        simulation.set_relative_speed_f64(
            if matches!(*strategy, TimeUpdateStrategy::Automatic) {
                0.
            } else {
                1.
            },
        );
    }

    /// Leave manual clocks untouched and discard pause time, including past debt.
    fn pace(
        real: Res<'_, Time<Real>>,
        strategy: Res<'_, TimeUpdateStrategy>,
        mut simulation: ResMut<'_, Time<Virtual>>,
        mut time: ResMut<'_, Time>,
        mut clock: ResMut<'_, Self>,
        mut metrics: ResMut<'_, ServerTickMetrics>,
    ) {
        if !matches!(*strategy, TimeUpdateStrategy::Automatic)
            || simulation.is_paused()
        {
            simulation.set_relative_speed_f64(1.);
            *clock = Self::default();
            return;
        }
        // Count the existing escalation events and actual repayment, ignoring rounding noise.
        let previous = clock.reported_debt;
        let behind = clock.debt >= DayTime::TICK.as_secs_f64();
        clock.advance(&real, &mut simulation, &mut time);
        metrics.current.overloads += u64::from(clock.reported_debt > previous);
        metrics.current.compensations +=
            u64::from(behind && simulation.delta() > real.delta());
        metrics.current.peak_debt = metrics
            .current
            .peak_debt
            .max(std::time::Duration::from_secs_f64(clock.debt));
    }

    /// Charge only the step actually applied after duration rounding and Bevy's cap.
    fn advance(
        &mut self,
        real: &Time<Real>,
        simulation: &mut Time<Virtual>,
        time: &mut Time,
    ) {
        let elapsed = real.delta_secs_f64();
        if elapsed == 0. {
            simulation.set_relative_speed_f64(1.);
            return;
        }
        self.average += (elapsed - self.average) * Self::WEIGHT;
        let target = self.average + self.debt * Self::CORRECTION;
        self.debt += elapsed;
        let step = target
            .min(Self::MAX_STEP)
            .min(simulation.max_delta().as_secs_f64())
            .min(self.debt);
        simulation.set_relative_speed_f64(step / elapsed);
        update_virtual_time(time, simulation, real);
        self.debt = (self.debt - simulation.delta_secs_f64()).max(0.);
        // Escalate only when the backlog doubles. The step is bounded but
        // unprocessed wall time stays accounted for until the server catches up.
        if self.debt > Self::MAX_STEP && self.debt >= 2. * self.reported_debt {
            tracing::warn!(
                "server fell {:.3} seconds behind real time",
                self.debt
            );
            self.reported_debt = self.debt;
        } else if self.reported_debt > 0.
            && self.debt < DayTime::TICK.as_secs_f64()
        {
            tracing::info!("server recovered to within one tick of real time");
            self.reported_debt = 0.;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// Long frames must book exactly the virtual delta, including a reduced Bevy cap.
    #[test]
    fn pacing_accounts_for_the_actual_virtual_step() {
        for (stall, cap) in [(900, 250), (2000, 250), (900, 40)] {
            let mut app = App::new();
            app.add_plugins((bevy::time::TimePlugin, ServerClock::install));
            app.finish();
            app.cleanup();
            let then = std::time::Instant::now()
                .checked_sub(Duration::from_millis(stall))
                .unwrap();
            let mut real = Time::<Real>::new(then);
            real.update_with_instant(then);
            app.insert_resource(real);
            app.world_mut()
                .resource_mut::<Time<Virtual>>()
                .set_max_delta(Duration::from_millis(cap));
            app.update();
            let world = app.world();
            let wall = world.resource::<Time<Real>>().delta_secs_f64();
            let step = world.resource::<Time<Virtual>>().delta();
            let debt = world.resource::<ServerClock>().debt;
            // A single real stall produces one escalation no matter how many steps follow.
            let report = world.resource::<ServerTickMetrics>().snapshot();
            assert_eq!(report.overloads, 1);
            assert!(report.peak_debt > Duration::from_millis(500));
            assert_eq!(step, world.resource::<Time>().delta());
            assert!(step <= Duration::from_millis(cap.min(200)));
            assert!((wall - step.as_secs_f64() - debt).abs() < 1e-8);
            // Feed a known normal interval so the next repayment is independent of test load.
            use bevy::ecs::system::RunSystemOnce;
            let world = app.world_mut();
            world
                .resource_mut::<Time<Real>>()
                .update_with_duration(DayTime::TICK);
            world.run_system_once(ServerClock::pace).unwrap();
            let report = world.resource::<ServerTickMetrics>().snapshot();
            assert_eq!(report.overloads, 1);
            assert_eq!(report.compensations, 1);
        }
    }

    /// Pausing discards outstanding debt. Manual updates must keep their
    /// supplied duration when the test runner resumes the world.
    #[test]
    fn paused_and_manual_clocks_do_not_repay_wall_time() {
        let mut app = App::new();
        app.add_plugins((bevy::time::TimePlugin, ServerClock::install));
        app.finish();
        app.cleanup();
        app.update();
        app.world_mut().resource_mut::<ServerClock>().debt = 1.5;
        app.world_mut().resource_mut::<Time<Virtual>>().pause();
        app.update();
        assert!(app.world().resource::<Time>().delta().is_zero());
        assert!(
            app.world().resource::<ServerClock>().debt.abs() < f64::EPSILON
        );
        app.world_mut().resource_mut::<Time<Virtual>>().unpause();
        let delta = Duration::from_millis(157);
        app.insert_resource(TimeUpdateStrategy::ManualDuration(delta));
        app.update();
        assert_eq!(app.world().resource::<Time>().delta(), delta);
        assert_eq!(app.world().resource::<Time<Virtual>>().delta(), delta);
        assert!(
            app.world().resource::<ServerClock>().debt.abs() < f64::EPSILON
        );
    }

    /// A long frame stays bounded and is recovered without running ahead of real time.
    #[test]
    fn the_server_recovers_lost_time_over_several_ticks() {
        let mut clock = ServerClock::default();
        let mut real = Time::<Real>::default();
        real.update_with_duration(Duration::ZERO);
        let mut simulation = Time::<Virtual>::default();
        let mut time = Time::default();
        let mut wall = 0.;
        let mut game = 0.;
        for i in 0..400 {
            real.update_with_duration(if i == 6 {
                Duration::from_millis(900)
            } else {
                DayTime::TICK
            });
            wall += real.delta_secs_f64();
            clock.advance(&real, &mut simulation, &mut time);
            let delta = time.delta_secs_f64();
            game += delta;
            assert!(delta <= 0.2 && delta > 0.);
            assert!(game <= wall + 1e-10);
            if i == 6 {
                assert!(clock.reported_debt > 0.6);
            }
        }
        assert!(clock.reported_debt.abs() < f64::EPSILON);
        assert!((wall - game).abs() < 1e-6);
    }

    /// A sustained slowdown must never discard elapsed time or exceed the
    /// per-update limit, including while the server is catching up.
    #[test]
    fn sustained_overload_recovers_without_a_time_jump() {
        let mut clock = ServerClock::default();
        let mut real = Time::<Real>::default();
        real.update_with_duration(Duration::ZERO);
        let mut simulation = Time::<Virtual>::default();
        let mut time = Time::default();
        for i in 0..500 {
            real.update_with_duration(if i < 100 {
                Duration::from_millis(300)
            } else {
                DayTime::TICK
            });
            clock.advance(&real, &mut simulation, &mut time);
            assert!(time.delta() <= Duration::from_millis(200));
            let lag = real.elapsed_secs_f64() - time.elapsed_secs_f64();
            assert!((lag - clock.debt).abs() < 1e-6);
            if i == 99 {
                assert!(lag >= 10.);
                assert!(
                    (lag * 0.5..=lag + 1e-6).contains(&clock.reported_debt)
                );
            }
        }
        assert!(clock.debt.abs() < 1e-6);
        assert!(clock.reported_debt.abs() < f64::EPSILON);
    }
}
