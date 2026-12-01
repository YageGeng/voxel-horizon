//! Distinct GPU readbacks and pooled wall-clock samples.
use bevy::diagnostic::DiagnosticsStore;
use std::time::Instant;

/// Main and render thread samples from the same epoch, with independent sample counts.
#[derive(Default)]
pub(super) struct Timings {
    wall: Vec<f64>,
    opaque: Vec<f64>,
    window: Option<ReadbackWindow>,
}

/// The readback cursor and sample offset belong to one measured round.
struct ReadbackWindow {
    last: Instant,
    start: usize,
}

impl Timings {
    /// Excludes warmup and prior rounds, even if the store still exposes their last GPU span.
    pub(super) fn begin_window(&mut self, start: Instant) {
        self.window = Some(ReadbackWindow {
            last: start,
            start: self.opaque.len(),
        });
    }

    /// Counts only the distinct GPU timestamps accepted since this round started.
    pub(super) fn current_readbacks(&self) -> usize {
        self.window
            .as_ref()
            .map_or(0, |w| self.opaque.len() - w.start)
    }

    /// Records every frame and each distinct valid opaque-pass GPU readback.
    pub(super) fn push(&mut self, wall: f64, diagnostics: &DiagnosticsStore) {
        self.wall.push(wall);
        let latest = diagnostics
            .iter()
            .filter(|d| {
                d.path()
                    .as_str()
                    .ends_with("/main_opaque_pass_3d/elapsed_gpu")
            })
            .filter_map(|d| d.measurement())
            .max_by_key(|m| m.time);
        if let (Some(m), Some(window)) = (latest, &mut self.window)
            && m.time > window.last
            && m.value.is_finite()
            && m.value > 0.
        {
            self.opaque.push(m.value);
            window.last = m.time;
        }
    }

    /// Pooled frame times are kept unrounded until calculating median and nearest-rank P95.
    #[expect(
        clippy::indexing_slicing,
        reason = "report requires nonempty samples; median and percentile ranks stay within them"
    )]
    fn quantiles(values: &mut [f64]) -> (f64, f64) {
        values.sort_unstable_by(f64::total_cmp);
        let n = values.len();
        (
            (values[(n - 1) / 2] + values[n / 2]) * 0.5,
            values[(95 * n).div_ceil(100) - 1],
        )
    }

    /// Reports wall and GPU timings for a fully sampled mode.
    pub(super) fn report(&mut self, name: &str, label: &str) -> bool {
        if self.opaque.is_empty() || self.wall.is_empty() {
            tracing::error!("Missing benchmark timings for {name} {label}");
            return false;
        }
        let fps =
            self.wall.len() as f64 * 1000. / self.wall.iter().sum::<f64>();
        let (median, p95) = Self::quantiles(&mut self.wall);
        let (gpu, _) = Self::quantiles(&mut self.opaque);
        println!(
            "{name} {label} {fps:.2} FPS, frame median {median:.3} ms P95 {p95:.3} ms ({} frames), opaque GPU median {gpu:.3} ms ({} readbacks)",
            self.wall.len(),
            self.opaque.len()
        );
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::diagnostic::{Diagnostic, DiagnosticMeasurement, DiagnosticPath};
    use std::time::Duration;

    /// A timestamp retained before either mode starts cannot stand in for current GPU readbacks.
    #[test]
    fn retained_and_repeated_readbacks_do_not_validate_a_round() {
        let mut store = DiagnosticsStore::default();
        let path =
            DiagnosticPath::new("render/main_opaque_pass_3d/elapsed_gpu");
        let mut pass = Diagnostic::new(path.clone());
        let start = Instant::now();
        pass.add_measurement(DiagnosticMeasurement {
            time: start,
            value: 4.25,
        });
        store.add(pass);
        let mut timings = Timings::default();
        for i in 1..=2 {
            let boundary = start + Duration::from_secs(i);
            timings.begin_window(boundary);
            timings.push(20., &store);
            assert_eq!(timings.current_readbacks(), 0);
            for n in 1..=2 {
                store.get_mut(&path).unwrap().add_measurement(
                    DiagnosticMeasurement {
                        time: boundary + Duration::from_millis(n),
                        value: 5.,
                    },
                );
                timings.push(20., &store);
                timings.push(20., &store);
                assert_eq!(timings.current_readbacks() as u64, n);
            }
        }
        assert_eq!(timings.opaque, vec![5.; 4]);
    }
}
