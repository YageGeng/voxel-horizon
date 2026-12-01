//! Paired ABBA runs with fixed scenery, per-camera geometry counts and fresh GPU timestamps.
mod capture;
mod scene;
mod timings;

use self::{
    capture::Capture,
    scene::{Scene, Viewpoint},
    timings::Timings,
};
use bevy::{
    diagnostic::DiagnosticsStore, ecs::system::SystemParam, prelude::*,
    render::diagnostic::RenderDiagnosticsPlugin, window::PrimaryWindow,
};
use std::time::Instant;
use voxel_render::TerrainQuality;
use voxel_world::{SectionCensus, SectionCulling, StreamingStats};

pub(super) struct Comparison;

impl Plugin for Comparison {
    /// Reuses the regular game and all its render settings in both halves of the comparison.
    fn build(&self, app: &mut App) {
        app.insert_resource(SectionCulling::Measure)
            .add_plugins(RenderDiagnosticsPlugin)
            .init_resource::<Capture>()
            .add_systems(Last, Self::deadline)
            .add_systems(
                Last,
                Epoch::sample.run_if(resource_exists::<voxel_assets::Blocks>),
            );
    }
}

impl Comparison {
    /// Ends stalled runs even if scene loading or single-camera validation prevents sampling.
    fn deadline(
        time: Res<'_, Time<Real>>,
        mut exit: MessageWriter<'_, AppExit>,
    ) {
        if time.elapsed_secs() >= 360. {
            tracing::error!(
                "Section visibility benchmark exceeded its 360-second deadline"
            );
            exit.write(AppExit::error());
        }
    }
}

/// Measurements and sample controls used by the in-window comparison.
#[derive(SystemParam)]
struct Readback<'w, 's> {
    stats: Res<'w, StreamingStats>,
    mode: ResMut<'w, SectionCulling>,
    census: Option<Res<'w, SectionCensus>>,
    diagnostics: Res<'w, DiagnosticsStore>,
    window: Single<'w, 's, &'static Window, With<PrimaryWindow>>,
    quality: Res<'w, TerrainQuality>,
    time: Res<'w, Time<Real>>,
    shader_clock: ResMut<'w, Time>,
    capture: Res<'w, Capture>,
}

/// Accumulates two samples per mode for each of the four viewpoints.
#[derive(Default)]
struct Epoch {
    index: usize,
    frame: usize,
    timings: [Timings; 2],
}

impl Epoch {
    const WARMUP: usize = 60;
    const FRAMES: usize = 180;

    /// Alternates baseline/cull/cull/baseline to reduce sensitivity to load and GPU warmup.
    fn sample(
        mut epoch: Local<'_, Self>,
        mut scene: Scene<'_, '_>,
        mut read: Readback<'_, '_>,
        mut commands: Commands<'_, '_>,
        mut exit: MessageWriter<'_, AppExit>,
    ) {
        if !read.stats.initial_done {
            return;
        }
        let index = epoch.index / 4;
        let Some(&(name, pose)) = Viewpoint::SCENES.get(index) else {
            return;
        };
        let cull = matches!(epoch.index % 4, 1 | 2);
        if epoch.frame == 0 {
            if epoch.index.is_multiple_of(4)
                && let Err(reason) = scene.place(pose)
            {
                tracing::error!(
                    "Cannot position the camera for {name}: {reason}"
                );
                exit.write(AppExit::error());
                return;
            }
            *read.mode = if cull {
                SectionCulling::Cull
            } else {
                SectionCulling::Measure
            };
        }
        if epoch.frame == 20 {
            Capture::request(
                &mut commands,
                &mut read.shader_clock,
                name,
                epoch.index % 4,
            );
        }
        if epoch.frame == Self::WARMUP / 2 {
            commands.insert_resource(SectionCensus::default());
        }
        let frame = epoch.frame;
        epoch.frame += 1;
        let [baseline, filtered] = &mut epoch.timings;
        let times = if cull { filtered } else { baseline };
        if frame + 1 == Self::WARMUP {
            times.begin_window(Instant::now());
        }
        if frame >= Self::WARMUP {
            times.push(read.time.delta_secs_f64() * 1000., &read.diagnostics);
        }
        if frame + 1 < Self::WARMUP + Self::FRAMES {
            return;
        }
        let readbacks = times.current_readbacks();
        if readbacks < Self::FRAMES.div_ceil(2) {
            tracing::error!(
                "Only {readbacks} fresh opaque-pass GPU samples for {name} round {}: need at least {} in {} frames",
                epoch.index % 4 + 1,
                Self::FRAMES.div_ceil(2),
                Self::FRAMES
            );
            exit.write(AppExit::error());
            return;
        }
        if epoch.index % 4 == 3 && !epoch.report(name, pose, &read) {
            exit.write(AppExit::error());
            return;
        }
        epoch.index += 1;
        epoch.frame = 0;
        if epoch.index == Viewpoint::SCENES.len() * 4 {
            if read.capture.compared == Viewpoint::SCENES.len() {
                exit.write(AppExit::Success);
            } else {
                tracing::error!("Incomplete paired window readbacks");
                exit.write(AppExit::error());
            }
        }
    }

    /// Verifies the final census and reports the paired timings for this viewpoint.
    fn report(
        &mut self,
        name: &str,
        pose: Viewpoint,
        read: &Readback<'_, '_>,
    ) -> bool {
        let Some(sample) = read
            .census
            .as_deref()
            .filter(|s| s.sampled && s.sections[0] > 0)
        else {
            tracing::error!("Missing section census for {name}");
            return false;
        };
        if pose == Viewpoint::Buried
            && (sample.sections[0] != sample.sections[1]
                || sample.triangles[0] != sample.triangles[1])
        {
            tracing::error!(
                "Buried camera lost terrain from its frustum: {sample:?}"
            );
            return false;
        }
        println!(
            "{name} {:?} {}x{} sections {:?}, triangles {:?}",
            *read.quality,
            read.window.physical_width(),
            read.window.physical_height(),
            sample.sections,
            sample.triangles
        );
        for (label, mut times) in ["baseline", "cull"]
            .into_iter()
            .zip(std::mem::take(&mut self.timings))
        {
            if !times.report(name, label) {
                return false;
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// A pending content load or absent camera cannot suppress the benchmark deadline.
    #[test]
    fn timeout_runs_before_content_or_camera_exists() {
        let mut app = App::new();
        app.init_resource::<Time<Real>>()
            .init_resource::<DiagnosticsStore>()
            .add_plugins(Comparison);
        app.update();
        assert!(app.should_exit().is_none());
        app.world_mut()
            .resource_mut::<Time<Real>>()
            .advance_by(Duration::from_secs(361));
        app.update();
        assert_eq!(app.should_exit(), Some(AppExit::error()));
    }
}
