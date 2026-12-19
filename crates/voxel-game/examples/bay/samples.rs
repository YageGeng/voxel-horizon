//! Matches values delivered in the same GPU readback before reporting bay measurements.
use std::time::Instant;

use super::{Bay, BayOutput};
use bevy::{
    diagnostic::{DiagnosticMeasurement, DiagnosticsStore},
    ecs::system::NonSendMarker,
    prelude::*,
    render::{
        RenderApp,
        diagnostic::{
            RecordDiagnostics, RenderDiagnosticsPlugin, resolve_encoder,
        },
        renderer::{
            RenderContext, RenderDevice, RenderGraph, RenderGraphSystems,
        },
        settings::WgpuFeatures,
    },
};

/// GPU span wrapping all of a frame's camera work.
const FRAME_SPAN: &str = "bay_frame";

/// Finds the paired GPU spans even when Bevy changes their parent diagnostic paths.
trait FrameTimings {
    /// Selects measurements delivered with the newest full-frame timestamp.
    fn frame_timings(&self) -> Option<(Instant, [f64; 2])>;
    /// Returns the latest GPU time on every path ending in this span label.
    fn measurements(
        &self,
        span: &str,
    ) -> impl Iterator<Item = &DiagnosticMeasurement>;
}

impl FrameTimings for DiagnosticsStore {
    /// The frame span anchors the water measurement to the same readback.
    fn frame_timings(&self) -> Option<(Instant, [f64; 2])> {
        let frame = self.measurements(FRAME_SPAN).max_by_key(|m| m.time)?;
        let water = self
            .measurements(voxel_render::UNDERWATER_ATTENUATION_PASS)
            .find(|m| m.time == frame.time)?;
        Some((frame.time, [frame.value, water.value]))
    }

    /// Bevy keeps old diagnostic paths after a span changes render threads.
    fn measurements(
        &self,
        span: &str,
    ) -> impl Iterator<Item = &DiagnosticMeasurement> {
        let suffix = format!("/{span}/elapsed_gpu");
        self.iter()
            .filter(move |d| d.path().as_str().ends_with(&suffix))
            .filter_map(|d| d.measurement())
    }
}

/// Distinct readbacks from the stationary camera, including warm-up.
#[derive(Default)]
pub(super) struct Samples {
    last: Option<Instant>,
    frames: Vec<[f64; 2]>,
}

impl Samples {
    const MEASURED: usize = 60;

    /// Installs encoder spans only for runs that request hardware timings.
    pub(super) fn register_timing(app: &mut App) {
        app.add_plugins(RenderDiagnosticsPlugin)
            .add_systems(Startup, Self::require_timestamps)
            .add_systems(Last, Self::collect.run_if(Bay::ready));
        app.sub_app_mut(RenderApp).add_systems(
            RenderGraph,
            (
                Self::frame_start
                    .in_set(RenderGraphSystems::Begin)
                    .before(RenderGraphSystems::Render),
                Self::frame_end
                    .after(RenderGraphSystems::Render)
                    .before(resolve_encoder),
            ),
        );
    }

    /// Fails early on backends where Bevy cannot write command encoder timestamps.
    fn require_timestamps(
        device: Res<'_, RenderDevice>,
        mut exit: MessageWriter<'_, AppExit>,
    ) {
        if cfg!(target_os = "macos")
            || !device
                .features()
                .contains(WgpuFeatures::TIMESTAMP_QUERY_INSIDE_ENCODERS)
        {
            tracing::error!(
                "Bay timing requires command encoder timestamps. Run bay census for optical coverage."
            );
            exit.write(AppExit::error());
        }
    }

    /// Begins a timestamp span before any camera work on the render thread.
    fn frame_start(mut ctx: RenderContext<'_, '_>, _: NonSendMarker) {
        let recorder = ctx.diagnostic_recorder();
        recorder
            .as_deref()
            .begin_time_span(ctx.command_encoder(), FRAME_SPAN.into());
    }

    /// Closes the span on the same thread before resolving the frame's queries.
    fn frame_end(mut ctx: RenderContext<'_, '_>, _: NonSendMarker) {
        let recorder = ctx.diagnostic_recorder();
        recorder.as_deref().end_time_span(ctx.command_encoder());
    }

    /// Discards warm-up readbacks before reporting or capturing the settled camera.
    pub(super) fn collect(
        mut state: Local<'_, Self>,
        diagnostics: Res<'_, DiagnosticsStore>,
        mut output: BayOutput<'_, '_>,
    ) {
        const TOTAL: usize = Bay::WARMUP + Samples::MEASURED;
        if state.frames.len() >= TOTAL {
            return;
        }
        let Some((stamp, pair)) = diagnostics.frame_timings() else {
            return;
        };
        if state.last.is_some_and(|last| last >= stamp) {
            return;
        }
        if pair.iter().any(|v| !v.is_finite() || *v <= 0.) {
            tracing::error!(
                "Invalid GPU timings for the submerged bay: {pair:?} ms"
            );
            output.exit.write(AppExit::error());
            return;
        }
        state.last = Some(stamp);
        state.frames.push(pair);
        if state.frames.len() == TOTAL {
            state.report_timings(output.bay.mode.msaa());
            output.finish();
        }
    }

    /// Computes the median and nearest-rank P95 of each paired timing series.
    fn report_timings(&self, msaa: Msaa) {
        const MIDDLE: usize = Samples::MEASURED / 2;
        const P95: usize = (Samples::MEASURED * 95).div_ceil(100) - 1;
        let timed = self
            .frames
            .last_chunk::<{ Self::MEASURED }>()
            .expect("complete timing window");
        for (name, mut values) in [
            ("water", timed.map(|[_, w]| w)),
            ("frame", timed.map(|[f, _]| f)),
        ] {
            values.sort_by(f64::total_cmp);
            let median = (values[MIDDLE - 1] + values[MIDDLE]) * 0.5;
            let p95 = values[P95];
            println!(
                "{name} {msaa:?}, {} frames, median {median:.3} ms, P95 {p95:.3} ms",
                values.len()
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{BayMode, depth::Coverage};
    use super::*;
    use bevy::camera::RenderTarget;
    use bevy::diagnostic::{Diagnostic, DiagnosticPath};
    use std::time::Duration;
    use voxel_render::CameraEnvironment;
    use voxel_world::{StreamingAnchor, StreamingStats};

    const FRAME: &str = "render/bay_frame/elapsed_gpu";
    const WATER: &str = "render/underwater attenuation/elapsed_gpu";
    const NESTED: &str = "render/bay_frame/underwater attenuation/elapsed_gpu";

    /// Drives the actual collector with timestamped diagnostic batches, without a graphics adapter.
    fn fixture(mode: BayMode, paths: &[&'static str]) -> App {
        let mut app = App::new();
        let mut diagnostics = DiagnosticsStore::default();
        for path in paths {
            diagnostics.add(Diagnostic::new(DiagnosticPath::new(*path)));
        }
        app.insert_resource(diagnostics)
            .init_resource::<Time>()
            .insert_resource(
                StreamingStats::builder().initial_done(true).build(),
            )
            .insert_resource(Bay {
                mode,
                capture: None,
                validated: true,
            });
        match mode {
            BayMode::Timing(_) => {
                app.add_systems(Last, Samples::collect.run_if(Bay::ready))
            },
            BayMode::Census => {
                app.add_systems(Last, Coverage::collect.run_if(Bay::ready))
            },
        };
        app.world_mut().spawn((
            StreamingAnchor,
            CameraEnvironment::builder().underwater(true).build(),
            RenderTarget::Image(Handle::<Image>::default().into()),
        ));
        app
    }

    /// Publishes the same arrival time for every measurement in one GPU readback.
    fn publish(app: &mut App, time: Instant, values: &[(&'static str, f64)]) {
        let mut store = app.world_mut().resource_mut::<DiagnosticsStore>();
        for &(path, value) in values {
            store
                .get_mut(&DiagnosticPath::new(path))
                .expect("registered path")
                .add_measurement(DiagnosticMeasurement { time, value });
        }
        app.update();
    }

    /// A stale matching suffix must never hide the current water measurement on another thread's path.
    #[test]
    fn timings_match_the_frame_before_selecting_a_water_path() {
        let mut app =
            fixture(BayMode::Timing(Msaa::Sample4), &[FRAME, WATER, NESTED]);
        let now = Instant::now();
        // The fixture paths must name the renderer's real span.
        assert!(WATER.contains(voxel_render::UNDERWATER_ATTENUATION_PASS));
        let first = app
            .world()
            .resource::<DiagnosticsStore>()
            .iter()
            .find(|d| [WATER, NESTED].contains(&d.path().as_str()))
            .unwrap();
        let (stale, fresh) = if first.path().as_str() == WATER {
            (WATER, NESTED)
        } else {
            (NESTED, WATER)
        };
        publish(&mut app, now, &[(stale, 4.)]);
        // Repeated and unmatched readbacks must not advance the measurement window.
        publish(&mut app, now + Duration::from_micros(1), &[(FRAME, 12.)]);
        for i in 1..=(Bay::WARMUP + Samples::MEASURED) {
            assert!(app.should_exit().is_none());
            publish(
                &mut app,
                now + Duration::from_millis(i as u64),
                &[(fresh, 4.), (FRAME, 12.)],
            );
            if i == 1 {
                app.update();
            }
        }
        assert_eq!(app.should_exit(), Some(AppExit::Success));
    }

    /// Counter-only adapters complete the census, even when no pixels can reuse their estimate.
    #[test]
    fn census_completes_without_an_encoder_timestamp() {
        let mut app = fixture(BayMode::Census, &[]);
        for _ in 0..Bay::WARMUP {
            app.update();
            assert!(!app.world().contains_resource::<Coverage>());
        }
        app.update();
        let coverage = app.world().resource::<Coverage>();
        coverage.complete(Ok(UVec2::new(1024, 0)));
        app.update();
        assert_eq!(app.should_exit(), Some(AppExit::Success));
    }

    /// Each counter may include a pixel at most once, even when every sample matches.
    #[test]
    fn census_fails_if_a_counter_exceeds_the_pixel_count() {
        let mut app = fixture(BayMode::Census, &[]);
        for _ in 0..=Bay::WARMUP {
            app.update();
        }
        app.world()
            .resource::<Coverage>()
            .complete(Ok(UVec2::new(0, Bay::SIZE.element_product() + 1)));
        app.update();
        assert_eq!(app.should_exit(), Some(AppExit::error()));
    }
}
