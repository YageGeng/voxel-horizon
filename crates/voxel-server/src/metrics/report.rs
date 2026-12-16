//! The fixed set of dimensions shared by server logs and headless measurements.

use std::{
    fmt,
    ops::Index,
    time::{Duration, UNIX_EPOCH},
};

use typed_builder::TypedBuilder;
use voxel_world::{CheckpointTiming, WildlifeStats};

/// Index a measured interval. Server systems keep their own scheduling dependencies.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Phase {
    Fixed,
    /// Terrain, drops and movement can overlap, so measure their shared wall interval.
    Simulation,
    /// Player movement is a subset of Simulation.
    Players,
    Wildlife,
    Post,
    /// Non-fixed work from session polling through the end of the server update.
    Update,
    Sessions,
    Streaming,
    Columns,
    /// Interest reconciliation, models and remaining schedule work.
    Tail,
    /// Checkpoint capture and synchronous barriers can be nested inside an update.
    Save,
}

impl Phase {
    pub(super) const ALL: [Self; 11] = [
        Self::Fixed,
        Self::Simulation,
        Self::Players,
        Self::Wildlife,
        Self::Post,
        Self::Update,
        Self::Sessions,
        Self::Streaming,
        Self::Columns,
        Self::Tail,
        Self::Save,
    ];
}

/// Exact nearest-rank times for one phase. Empty windows have zero durations.
#[derive(Debug, Clone, Copy, TypedBuilder)]
#[builder(field_defaults(default))]
pub struct PhaseTiming {
    /// Number of retained samples used for the distribution.
    pub count: usize,
    /// Further samples omitted after this phase reached its storage limit.
    pub omitted: u64,
    pub mean: Duration,
    pub p50: Duration,
    pub p95: Duration,
    pub p99: Duration,
    pub max: Duration,
}

impl PhaseTiming {
    /// Keep the overflow count when summarizing the bounded prefix of this phase.
    pub(super) fn summarize(&mut self, samples: &mut [Duration]) {
        let omitted = self.omitted;
        *self = Self::from(samples);
        self.omitted = omitted;
    }
}

impl From<&mut [Duration]> for PhaseTiming {
    /// Sort only at report time and use the same ranks in the longer wildlife pressure runs.
    fn from(samples: &mut [Duration]) -> Self {
        let count = samples.len();
        if count == 0 {
            return Self::builder().build();
        }
        samples.sort_unstable();
        let rank = |p: usize| {
            samples
                .get((count * p).div_ceil(100) - 1)
                .copied()
                .unwrap_or_default()
        };
        Self::builder()
            .count(count)
            .mean(samples.iter().sum::<Duration>() / count as u32)
            .p50(rank(50))
            .p95(rank(95))
            .p99(rank(99))
            .max(rank(100))
            .build()
    }
}

/// Completed worker timings are totals, independent of the sampled backlog peaks.
#[derive(Clone, Copy, Debug, TypedBuilder)]
#[builder(field_defaults(default))]
pub struct WorkerStats {
    pub completed: u64,
    pub wait: Duration,
    pub run: Duration,
    pub queued_peak: usize,
    pub in_flight_peak: usize,
}

impl fmt::Display for WorkerStats {
    /// Queue and execution averages exclude the interval until the next poll.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let scale = 1000. / self.completed.max(1) as f64;
        write!(
            f,
            "n={} wait/run_ms={:.3}/{:.3} queue/flight_peak={}/{}",
            self.completed,
            self.wait.as_secs_f64() * scale,
            self.run.as_secs_f64() * scale,
            self.queued_peak,
            self.in_flight_peak
        )
    }
}

/// One admitted baseline per consumer. A worker may complete in the following window.
#[derive(Clone, Copy, Debug, TypedBuilder)]
#[builder(field_defaults(default))]
pub struct ColumnStats {
    pub requests: u64,
    pub distinct: usize,
    pub capped: bool,
    pub shared: u64,
    pub encoded_bytes: u64,
}

impl ColumnStats {
    /// Do not infer savings from an empty sample or from a saturated distinct counter.
    pub fn duplicate_ratio(&self) -> Option<f64> {
        (self.requests != 0 && !self.capped)
            .then(|| 1. - self.distinct as f64 / self.requests as f64)
    }
}

/// Outbound application messages and QUIC path losses have different units.
#[derive(Clone, Copy, Debug, TypedBuilder)]
#[builder(field_defaults(default))]
pub struct NetworkStats {
    /// Accepted application sends, including lossy traffic.
    pub queued: u64,
    /// Actual Full responses, including retries.
    pub full: u64,
    /// Unsent controls and terrain frames sampled at the end of each update.
    pub backlog_peak: usize,
    /// Only closed windows sample Quinn; local-only sessions have no packet-loss source.
    #[builder(default)]
    pub lost_packets: Option<u64>,
}

/// A bounded, player-independent snapshot, including the most recent durable checkpoint.
#[derive(Clone, Copy, Debug, TypedBuilder)]
#[builder(field_defaults(default))]
pub struct TickReport {
    #[builder(default = std::array::from_fn(|_| PhaseTiming::builder().build()))]
    pub(super) phases: [PhaseTiming; Phase::ALL.len()],
    pub elapsed: Duration,
    pub over_budget: u64,
    pub catch_up: u64,
    pub overloads: u64,
    pub compensations: u64,
    pub peak_debt: Duration,
    #[builder(default = WorkerStats::builder().build())]
    pub generation: WorkerStats,
    #[builder(default = WorkerStats::builder().build())]
    pub encoding: WorkerStats,
    #[builder(default = ColumnStats::builder().build())]
    pub columns: ColumnStats,
    #[builder(default = NetworkStats::builder().build())]
    pub network: NetworkStats,
    #[builder(default)]
    pub checkpoint: Option<CheckpointTiming>,
    pub wildlife_peak: WildlifeStats,
}

impl Index<Phase> for TickReport {
    type Output = PhaseTiming;

    /// Only the closed phase enum can index a report.
    fn index(&self, phase: Phase) -> &Self::Output {
        self.phases
            .get(phase as usize)
            .expect("one timing per phase")
    }
}

impl fmt::Display for TickReport {
    /// Keep formatting off the tick path and omit all connection and terrain identities.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "server ticks {:.1}s over_budget={} catch_up={} overloads={} compensations={} debt_peak_ms={:.2} n/mean/p50/p95/max_ms",
            self.elapsed.as_secs_f64(),
            self.over_budget,
            self.catch_up,
            self.overloads,
            self.compensations,
            self.peak_debt.as_secs_f64() * 1000.
        )?;
        for phase in Phase::ALL {
            let t = self[phase];
            if t.count != 0 {
                write!(
                    f,
                    " {phase:?}={}/{:.3}/{:.3}/{:.3}/{:.3}",
                    t.count,
                    t.mean.as_secs_f64() * 1000.,
                    t.p50.as_secs_f64() * 1000.,
                    t.p95.as_secs_f64() * 1000.,
                    t.max.as_secs_f64() * 1000.
                )?;
                // Name the truncated distribution without changing normal log lines.
                if t.omitted > 0 {
                    write!(f, " {phase:?}_omitted={}", t.omitted)?;
                }
            }
        }
        let c = self.columns;
        write!(
            f,
            " gen[{}] encode[{}] requests={} distinct{}{} duplicate=",
            self.generation,
            self.encoding,
            c.requests,
            if c.capped { ">=" } else { "=" },
            c.distinct
        )?;
        match c.duplicate_ratio() {
            Some(fraction) => write!(f, "{:.1}%", 100. * fraction)?,
            None => f.write_str("n/a")?,
        }
        let n = self.network;
        write!(
            f,
            " shared={} encoded_B={} queued={} full={} backlog_peak={} quic_lost=",
            c.shared, c.encoded_bytes, n.queued, n.full, n.backlog_peak
        )?;
        match n.lost_packets {
            Some(lost) => write!(f, "{lost}")?,
            None => f.write_str("n/a")?,
        }
        let w = self.wildlife_peak;
        write!(
            f,
            " wildlife_peak[expansions={} waiting={} probes={}] checkpoint=",
            w.expansions, w.waiting, w.probe_reads
        )?;
        match self.checkpoint {
            Some(sample) => write!(
                f,
                "{} unix_s={} blocked_ms={:.3}",
                if sample.background { "async" } else { "sync" },
                sample
                    .finished
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_secs(),
                sample.blocked.as_secs_f64() * 1000.
            ),
            None => f.write_str("none"),
        }
    }
}
