//! Adapt streaming limits to the previous pass.
use std::time::{Duration, Instant};
/// Reduce new work after a costly streaming pass and recover in small steps with spare time.
#[derive(Debug)]
pub(super) struct WorkBudget {
    pub(super) start: Instant,
    share: usize,
}

impl Default for WorkBudget {
    /// Begin a fresh world with its full configured limits.
    fn default() -> Self {
        Self {
            start: Instant::now(),
            share: Self::FULL,
        }
    }
}

impl WorkBudget {
    const FULL: usize = 8;

    /// Scale both task admissions and retirements without starving a nonzero small limit.
    pub(super) fn limit(&self, maximum: usize) -> usize {
        maximum.saturating_mul(self.share).div_ceil(Self::FULL)
    }

    /// Leave headroom within a 64 Hz tick; hysteresis avoids oscillating around the target.
    pub(super) fn observe(&mut self, elapsed: Duration) {
        if elapsed > Duration::from_millis(10) {
            self.share = (self.share / 2).max(1);
        } else if elapsed < Duration::from_millis(7) {
            self.share = (self.share + 1).min(Self::FULL);
        }
    }
}
