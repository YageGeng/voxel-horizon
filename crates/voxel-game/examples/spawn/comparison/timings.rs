//! Distinct GPU readbacks and pooled wall-clock samples.
use bevy::diagnostic::{DiagnosticPath, DiagnosticsStore};
use std::time::Instant;

/// Main and render thread samples from the same epoch, with independent sample counts.
#[derive(Default)]
pub(super) struct Timings {
    wall: Vec<f64>,
    gpu: OpaqueSamples,
    window: Option<ReadbackWindow>,
}

/// GPU elapsed time and optional pipeline statistics for the measured opaque pass.
#[derive(Default)]
struct OpaqueSamples {
    pipeline: [Vec<f64>; 2],
    elapsed: Vec<f64>,
}

/// The readback cursor and sample offset belong to one measured round.
struct ReadbackWindow {
    last: Instant,
    start: usize,
    vertex_start: usize,
}

impl Timings {
    /// Excludes warmup and prior rounds, even if the store still exposes their last GPU span.
    pub(super) fn begin_window(&mut self, start: Instant) {
        self.window = Some(ReadbackWindow {
            last: start,
            start: self.gpu.elapsed.len(),
            vertex_start: self.gpu.pipeline[0].len(),
        });
    }

    /// Counts only the distinct GPU timestamps accepted since this round started.
    pub(super) fn current_readbacks(&self) -> usize {
        self.window
            .as_ref()
            .map_or(0, |w| self.gpu.elapsed.len() - w.start)
    }

    /// Counts vertex statistics paired with a fresh elapsed-time sample in this round.
    pub(super) fn current_vertex_readbacks(&self) -> usize {
        self.window
            .as_ref()
            .map_or(0, |w| self.gpu.pipeline[0].len() - w.vertex_start)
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
            // Counters are optional on adapters that only expose timestamps.
            const PATHS: [DiagnosticPath; 2] = [
                DiagnosticPath::const_new(
                    "render/main_opaque_pass_3d/vertex_shader_invocations",
                ),
                DiagnosticPath::const_new(
                    "render/main_opaque_pass_3d/fragment_shader_invocations",
                ),
            ];
            for (values, path) in self.gpu.pipeline.iter_mut().zip(&PATHS) {
                if let Some(sample) =
                    diagnostics.get(path).and_then(|d| d.measurement())
                    && sample.time == m.time
                    && sample.value.is_finite()
                    && sample.value >= 0.
                {
                    values.push(sample.value);
                }
            }
            self.gpu.elapsed.push(m.value);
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
    pub(super) fn report(
        &mut self,
        name: &str,
        label: &str,
    ) -> Result<Option<f64>, ()> {
        if self.gpu.elapsed.is_empty() || self.wall.is_empty() {
            tracing::error!("Missing benchmark timings for {name} {label}");
            return Err(());
        }
        let fps =
            self.wall.len() as f64 * 1000. / self.wall.iter().sum::<f64>();
        let (median, p95) = Self::quantiles(&mut self.wall);
        let (gpu, _) = Self::quantiles(&mut self.gpu.elapsed);
        println!(
            "{name} {label} {fps:.2} FPS, frame median {median:.3} ms P95 {p95:.3} ms ({} frames), opaque GPU median {gpu:.3} ms ({} readbacks)",
            self.wall.len(),
            self.gpu.elapsed.len()
        );
        let [vertices, fragments] =
            self.gpu.pipeline.each_mut().map(|values| {
                (!values.is_empty()).then(|| Self::quantiles(values).0)
            });
        if let (Some(v), Some(f)) = (vertices, fragments) {
            println!(
                "{name} {label} opaque GPU invocations: {v:.0} vertex, {f:.0} fragment"
            );
        }
        Ok(vertices)
    }

    /// Fixed views must retire a substantial part of the predicted work; a buried view draws the identical mesh.
    pub(super) fn check_vertices(
        [full, ranges]: [f64; 2],
        [before, after]: [usize; 2],
        buried: bool,
    ) -> Result<(), &'static str> {
        if full <= 0. || ranges <= 0. || before == 0 {
            return Err("empty opaque GPU workload");
        }
        if buried {
            return ((ranges - full).abs() < 1.)
                .then_some(())
                .ok_or("buried view changed its vertex workload");
        }
        // Triangles and shader invocations differ because of the vertex cache and other objects in the pass.
        // Requiring half the predicted fractional saving also rejects a fallback that only skips whole chunks.
        let saved = before.saturating_sub(after) as f64 / before as f64;
        if saved > 0. && (full - ranges) / full >= 0.5 * saved {
            Ok(())
        } else {
            Err(
                "visible index ranges did not reduce the measured vertex workload",
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::diagnostic::{Diagnostic, DiagnosticMeasurement, DiagnosticPath};
    use std::time::Duration;

    /// A plausible CPU census must not mask a full-draw fallback or culling inside a buried camera.
    #[test]
    fn range_validation_requires_gpu_work_to_match_the_fixture() {
        assert!(
            Timings::check_vertices([1_000., 980.], [500, 250], false).is_err()
        );
        Timings::check_vertices([1_000., 510.], [500, 250], false)
            .expect("expected GPU workload");
        assert!(
            Timings::check_vertices([1_000., 510.], [500, 500], true).is_err()
        );
        Timings::check_vertices([1_000., 1_000.], [500, 500], true)
            .expect("expected GPU workload");
    }

    /// A vertex counter from a different GPU readback or an earlier round cannot validate the current sample.
    #[test]
    fn vertex_queries_must_match_the_same_gpu_readback() {
        let elapsed =
            DiagnosticPath::new("render/main_opaque_pass_3d/elapsed_gpu");
        let vertex = DiagnosticPath::new(
            "render/main_opaque_pass_3d/vertex_shader_invocations",
        );
        let mut store = DiagnosticsStore::default();
        for path in [&elapsed, &vertex] {
            store.add(Diagnostic::new(path.clone()));
        }
        let mut times = Timings::default();
        let start = Instant::now();
        times.begin_window(start);
        for (frame, offset, count) in [(2, 1, 0), (4, 4, 1)] {
            for (path, millis) in [(&elapsed, frame), (&vertex, offset)] {
                store.get_mut(path).unwrap().add_measurement(
                    DiagnosticMeasurement {
                        time: start + Duration::from_millis(millis),
                        value: 32.,
                    },
                );
            }
            times.push(1., &store);
            assert_eq!(times.current_vertex_readbacks(), count);
        }
        times.begin_window(start + Duration::from_millis(5));
        times.push(1., &store);
        assert_eq!(times.current_vertex_readbacks(), 0);
    }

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
        assert_eq!(timings.gpu.elapsed, vec![5.; 4]);
    }
}
