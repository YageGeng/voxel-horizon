//! Windowed server wall times, with a separate series for each clock domain.

mod report;
mod transport;
pub use report::{
    ColumnStats, NetworkStats, Phase, PhaseTiming, TickReport, WorkerStats,
};
pub(crate) use transport::ServerIo;

use std::{
    collections::HashSet,
    time::{Duration, Instant},
};

use bevy::{
    app::{FixedMain, Main},
    ecs::system::SystemParam,
    prelude::*,
    time::TimeUpdateStrategy,
};
use typed_builder::TypedBuilder;
use voxel_core::DayTime;
use voxel_world::{
    Animals, CheckpointWriteFailed, GenTask, StreamingStats, WorldSave,
};

use crate::{ServerTransport, sessions::ServerSessions};

/// Observe queue ownership only after all schedules and deferred save observers have finished.
#[derive(SystemParam, TypedBuilder)]
struct UpdateStats<'w, 's> {
    time: Res<'w, Time<Real>>,
    strategy: Res<'w, TimeUpdateStrategy>,
    // Consecutive finish timestamps cover the idle gap and the complete current frame.
    last_finish: Local<'s, Option<Instant>>,
    sessions: Res<'w, ServerSessions>,
    streaming: Res<'w, StreamingStats>,
    tasks: Query<'w, 's, (), With<GenTask>>,
    #[builder(default)]
    save: Option<Res<'w, WorldSave>>,
    transport: Res<'w, ServerTransport>,
    sends: ResMut<'w, transport::Sends>,
    exits: MessageReader<'w, 's, AppExit>,
}

/// Only one open window and one completed summary are retained per server.
#[derive(Resource, TypedBuilder)]
#[builder(
    builder_method(vis = ""),
    builder_type(vis = ""),
    field_defaults(default)
)]
pub struct ServerTickMetrics {
    #[builder(default = TickReport::builder().build())]
    pub(crate) current: TickReport,
    #[builder(default)]
    previous: Option<TickReport>,
    samples: [Vec<Duration>; Phase::ALL.len()],
    versions: HashSet<u64>,
    #[builder(default)]
    fixed_start: Option<Instant>,
    #[builder(default)]
    update_start: Option<Instant>,
    #[builder(default)]
    boundary: Option<Instant>,
    had_step: bool,
    generated: (u64, Duration, Duration),
    lost: u64,
}

impl Default for ServerTickMetrics {
    /// Start with no samples; the first server update need not run a fixed step.
    fn default() -> Self {
        Self::builder().build()
    }
}

impl ServerTickMetrics {
    /// Wall time advances independently of virtual pauses and overload smoothing.
    pub const INTERVAL: Duration = Duration::from_secs(10);
    const VERSION_LIMIT: usize = 8192;
    // Keep even manually driven, zero-delta apps bounded.
    const SAMPLE_LIMIT: usize = 8192;

    /// Bracket each individual fixed schedule, including multiple runs inside one app update.
    pub(crate) fn install(app: &mut App) {
        // Bevy runs these drivers on the owning thread. Bracketing their system sets includes
        // all of FixedFirst and FixedLast and avoids waking a worker pool for empty schedules.
        app.init_resource::<Self>()
            .init_resource::<transport::Sends>()
            .add_observer(Self::failed_barrier)
            .add_systems(
                FixedMain,
                (
                    Self::begin_fixed.before(FixedMain::run_fixed_main),
                    Self::end_fixed.after(FixedMain::run_fixed_main),
                ),
            )
            .add_systems(Main, Self::finish.after(Main::run_main));
    }

    /// Failed chunk writes never reach the checkpoint publisher that times successful barriers.
    fn failed_barrier(
        event: On<'_, '_, CheckpointWriteFailed>,
        mut metrics: ResMut<'_, Self>,
    ) {
        metrics.record(Phase::Save, event.blocked);
    }

    /// Return a read-only summary of the open window without consuming its samples.
    pub fn snapshot(&self) -> TickReport {
        let mut report = self.current;
        for (phase, samples) in report.phases.iter_mut().zip(&self.samples) {
            phase.summarize(&mut samples.clone());
        }
        report
    }

    /// Most recent completed window, if the server has reached a reporting boundary.
    pub fn last_report(&self) -> Option<&TickReport> {
        self.previous.as_ref()
    }

    /// Reuse all sample storage; checkpoint recency and cumulative counter baselines persist.
    fn rotate(&mut self) {
        for (phase, samples) in
            self.current.phases.iter_mut().zip(&mut self.samples)
        {
            phase.summarize(samples);
            samples.clear();
        }
        tracing::info!("{}", self.current);
        self.previous = Some(self.current);
        self.current = TickReport::builder()
            .checkpoint(self.current.checkpoint)
            .build();
        self.versions.clear();
    }

    /// Charge the budget only to individual completed fixed steps.
    pub(crate) fn record(&mut self, phase: Phase, elapsed: Duration) {
        // Count every budget violation even when the distribution is truncated.
        if phase == Phase::Fixed {
            self.current.over_budget += u64::from(elapsed > DayTime::TICK);
        }
        let samples = self
            .samples
            .get_mut(phase as usize)
            .expect("one series per phase");
        if samples.len() < Self::SAMPLE_LIMIT {
            samples.push(elapsed);
        } else {
            // Only finish has the complete send, checkpoint and transport counters.
            self.current
                .phases
                .get_mut(phase as usize)
                .expect("one timing per phase")
                .omitted += 1;
        }
    }

    /// Count a captured baseline once, independent of its fragments and send retries.
    pub(crate) fn request(&mut self, version: u64, shared: bool) {
        let columns = &mut self.current.columns;
        columns.requests += 1;
        columns.shared += u64::from(shared);
        if self.versions.len() < Self::VERSION_LIMIT {
            self.versions.insert(version);
            columns.distinct = self.versions.len();
        } else if !self.versions.contains(&version) {
            columns.capped = true;
        }
    }

    /// Start before terrain, movement and drop systems without ordering those systems against each other.
    fn begin_fixed(mut metrics: ResMut<'_, Self>) {
        metrics.fixed_start = Some(Instant::now());
    }

    /// The wildlife set follows all simulation work; FixedPostUpdate begins after it returns.
    pub(crate) fn wildlife(&mut self, began: Instant) {
        let Some(start) = self.fixed_start else {
            return;
        };
        let now = Instant::now();
        self.record(Phase::Simulation, began.saturating_duration_since(start));
        self.record(Phase::Wildlife, now.saturating_duration_since(began));
        self.boundary = Some(now);
    }

    /// Sample the actual wildlife counters each step, including intermediate catch-up steps.
    fn end_fixed(mut metrics: ResMut<'_, Self>, animals: Res<'_, Animals>) {
        let now = Instant::now();
        let Some(start) = metrics.fixed_start.take() else {
            return;
        };
        metrics.record(Phase::Fixed, now.saturating_duration_since(start));
        if let Some(post) = metrics.boundary.take() {
            metrics.record(Phase::Post, now.saturating_duration_since(post));
        }
        if metrics.had_step {
            metrics.current.catch_up += 1;
        }
        metrics.had_step = true;
        metrics.current.wildlife_peak.observe(animals.stats);
    }

    /// Session polling starts Update, before deferred disconnect saves and StreamingSet::Plan.
    pub(crate) fn sessions(&mut self, start: Instant) {
        self.update_start = Some(start);
        self.record(Phase::Sessions, start.elapsed());
    }

    /// Column replication runs after StreamingSet::Collect, before the remaining interest updates.
    pub(crate) fn columns(&mut self, start: Instant) {
        let now = Instant::now();
        self.record(Phase::Columns, now.saturating_duration_since(start));
        self.boundary = Some(now);
    }

    /// Read the existing lifetime generation totals as deltas without resetting StreamingStats.
    fn generation(&mut self, stats: &StreamingStats, active: usize) {
        let generation = &mut self.current.generation;
        let (completed, wait, run) = self.generated;
        generation.completed += stats.generated.saturating_sub(completed);
        generation.wait += stats.gen_wait.saturating_sub(wait);
        generation.run += stats.gen_time.saturating_sub(run);
        generation.queued_peak = generation.queued_peak.max(stats.queued);
        generation.in_flight_peak = generation.in_flight_peak.max(active);
        self.generated = (stats.generated, stats.gen_wait, stats.gen_time);
    }

    /// Sample bounded application queues after the last send. A ready job is waiting for the link.
    fn queues(&mut self, frame: &UpdateStats<'_, '_>) {
        let (mut pending, mut active, mut backlog) = (0, 0, 0);
        for (&conn, peer) in &frame.sessions.peers {
            backlog += peer.controls.len();
            if let Some(session) = &peer.session {
                let (waiting, workers, ready) = session.chunks.backlog();
                // A shared column may still wait for terrain but will never enter the encoder.
                if waiting > 0
                    && !frame.transport.endpoint().shares_columns(conn)
                {
                    pending += waiting;
                }
                active += workers;
                backlog += ready;
            }
        }
        let encode = &mut self.current.encoding;
        encode.queued_peak = encode.queued_peak.max(pending);
        encode.in_flight_peak = encode.in_flight_peak.max(active);
        let network = &mut self.current.network;
        network.backlog_peak = network.backlog_peak.max(backlog);
    }

    /// End the non-fixed interval before sorting or logging; poll transport diagnostics only on rollover.
    fn finish(mut metrics: ResMut<'_, Self>, mut frame: UpdateStats<'_, '_>) {
        let now = Instant::now();
        if let Some(start) = metrics.update_start.take() {
            metrics.record(Phase::Update, now.saturating_duration_since(start));
            if let Some(tail) = metrics.boundary.take() {
                metrics
                    .record(Phase::Tail, now.saturating_duration_since(tail));
            }
        }
        metrics.had_step = false;
        metrics.generation(&frame.streaming, frame.tasks.iter().len());
        metrics.queues(&frame);
        // Both fixed broadcasts and Update sends contribute exactly once at frame end.
        metrics.current.network.queued +=
            std::mem::take(&mut frame.sends.queued);
        metrics.current.network.full += std::mem::take(&mut frame.sends.full);
        metrics.current.checkpoint =
            frame.save.as_deref().and_then(WorldSave::last_checkpoint);
        // Bevy's automatic delta ends at First. Use the same end timestamp as Update
        // so that a slow final frame belongs entirely to the window it closes.
        let previous = frame.last_finish.replace(now);
        metrics.current.elapsed += match *frame.strategy {
            TimeUpdateStrategy::Automatic => now.saturating_duration_since(
                previous.or_else(|| frame.time.last_update()).unwrap_or(now),
            ),
            // Manual clocks must remain independent of real time spent in tests or replays.
            _ => frame.time.delta(),
        };
        // A shutdown report includes the final save even for short-lived dedicated servers.
        if frame.exits.read().next().is_some()
            || metrics.current.elapsed >= Self::INTERVAL
            || metrics
                .samples
                .iter()
                .any(|s| s.len() >= Self::SAMPLE_LIMIT)
        {
            if let Some(total) = frame.transport.endpoint().lost_packets() {
                metrics.current.network.lost_packets =
                    Some(total.saturating_sub(metrics.lost));
                metrics.lost = total;
            }
            metrics.rotate();
        }
    }
}

// Deterministic boundaries for slow ticks, nearest ranks and capped version identity.
#[cfg(test)]
mod tests {
    use super::*;

    /// Nearest rank uses the lower median for even sample counts and never rounds milliseconds first.
    #[test]
    fn distributions_cover_empty_singleton_and_unsorted_samples() {
        let mut samples: Vec<_> =
            (1..=20).rev().map(Duration::from_nanos).collect();
        let stats = PhaseTiming::from(samples.as_mut_slice());
        assert_eq!(stats.count, 20);
        assert_eq!(stats.mean, Duration::from_nanos(10));
        assert_eq!(stats.p50, Duration::from_nanos(10));
        assert_eq!(stats.p95, Duration::from_nanos(19));
        assert_eq!(stats.p99, Duration::from_nanos(20));
        assert_eq!(stats.max, Duration::from_nanos(20));
        samples.truncate(1);
        let only = PhaseTiming::from(samples.as_mut_slice());
        assert_eq!(only.p95, Duration::from_nanos(1));
        samples.clear();
        assert_eq!(
            PhaseTiming::from(samples.as_mut_slice()).max,
            Duration::ZERO
        );
    }

    /// Do not count the nominal step or a long Update against the fixed budget.
    #[test]
    fn budget_compares_fixed_steps_at_nanosecond_precision() {
        let mut metrics = ServerTickMetrics::default();
        metrics.record(Phase::Fixed, DayTime::TICK);
        metrics.record(Phase::Fixed, DayTime::TICK + Duration::from_nanos(1));
        metrics.record(Phase::Update, Duration::from_secs(1));
        let report = metrics.snapshot();
        assert_eq!(report.over_budget, 1);
        assert_eq!(report[Phase::Fixed].count, 2);
        assert_eq!(report[Phase::Update].count, 1);
    }

    /// A saturated set reports a lower bound instead of treating untracked versions as duplicates.
    #[test]
    fn column_cardinality_is_bounded_until_rollover() {
        let mut metrics = ServerTickMetrics::default();
        for n in 0..ServerTickMetrics::VERSION_LIMIT as u64 {
            metrics.request(n, false);
            metrics.request(n, false);
        }
        let stats = metrics.snapshot().columns;
        assert_eq!(stats.duplicate_ratio(), Some(0.5));
        metrics.request(u64::MAX, false);
        let capped = metrics.snapshot().columns;
        assert_eq!(capped.distinct, ServerTickMetrics::VERSION_LIMIT);
        assert_eq!(capped.requests, stats.requests + 1);
        assert_eq!(capped.duplicate_ratio(), None);
        metrics.rotate();
        metrics.request(0, true);
        let next = metrics.snapshot().columns;
        assert_eq!((next.requests, next.distinct, next.shared), (1, 1, 1));
        assert_eq!(next.duplicate_ratio(), Some(0.));
    }

    /// A burst of observers must wait for the frame's send and QUIC counters before rollover.
    #[test]
    fn direct_observer_samples_cannot_grow_past_the_window_limit() {
        let mut app = App::new();
        let host =
            voxel_net::QuicServer::bind(([127, 0, 0, 1], 0).into()).unwrap();
        app.add_plugins(MinimalPlugins)
            .insert_resource(ServerTransport::Dedicated(host))
            .init_resource::<Animals>()
            .init_resource::<ServerSessions>()
            .init_resource::<StreamingStats>();
        ServerTickMetrics::install(&mut app);
        let mut metrics = app.world_mut().resource_mut::<ServerTickMetrics>();
        for _ in 0..ServerTickMetrics::SAMPLE_LIMIT + 3 {
            metrics.record(Phase::Save, Duration::from_millis(1));
        }
        assert!(metrics.last_report().is_none(), "closed during capture");
        assert_eq!(
            metrics.snapshot()[Phase::Save].count,
            ServerTickMetrics::SAMPLE_LIMIT
        );
        assert_eq!(metrics.snapshot()[Phase::Save].omitted, 3);
        app.world_mut().resource_mut::<transport::Sends>().full = 7;
        app.update();
        let metrics = app.world().resource::<ServerTickMetrics>();
        let closed = metrics.last_report().expect("close at frame end");
        assert_eq!(closed[Phase::Save].count, ServerTickMetrics::SAMPLE_LIMIT);
        assert_eq!(closed[Phase::Save].omitted, 3);
        assert!(closed.to_string().contains("Save_omitted=3"));
        assert_eq!(closed.network.full, 7);
        assert_eq!(closed.network.lost_packets, Some(0));
        assert_eq!(metrics.snapshot()[Phase::Save].count, 0);
        assert_eq!(metrics.snapshot()[Phase::Save].omitted, 0);
    }
}
