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
    diagnostic::DiagnosticsStore,
    ecs::system::SystemParam,
    prelude::*,
    render::{
        diagnostic::RenderDiagnosticsPlugin, renderer::RenderDevice,
        settings::WgpuFeatures,
    },
    window::PrimaryWindow,
};
use std::time::Instant;
use voxel_render::ShaderOptions;
use voxel_scene::{
    ChunkMeshes, FaceCulling, MeshTask, SectionCensus, SectionCulling,
    TerrainOrder,
};
use voxel_world::{NeedsMesh, StreamingStats};

/// Optimization varied between rounds; all other terrain settings stay fixed.
#[derive(Resource, Clone, Copy, PartialEq, Eq)]
pub(super) enum Comparison {
    Sections,
    /// Compare the supplied submission order against near-to-far on identical meshes.
    Order,
    /// Compare full and partial index draws on identical ordered meshes.
    Ranges,
    /// Exercise live remeshing in the same world and check paired screenshots.
    Faces,
    /// Select a fixed layout before streaming begins so asset replacement cannot bias spawn timings.
    Spawn(FaceCulling, TerrainOrder),
}

impl Plugin for Comparison {
    /// Reuses the regular game and all its render settings in both halves of the comparison.
    fn build(&self, app: &mut App) {
        if *self != Comparison::Sections {
            app.insert_resource(bevy::winit::WinitSettings::continuous())
                .add_systems(Startup, Self::unlimit_presentation);
        }
        if let Self::Spawn(layout, order) = self {
            app.insert_resource(*order)
                .insert_resource(*layout)
                .add_systems(Last, super::SpawnFrames::sample);
            let enabled = *layout == FaceCulling::Enabled;
            println!(
                "Fresh spawn benchmark, order {order:?}, directional face culling enabled = {enabled}"
            );
            return;
        }
        // Terrain-only ABBA readbacks require the same unobstructed foreground across all rounds.
        app.insert_resource(voxel_avatar::HidePlayerAvatar);
        app.insert_resource(match self {
            Self::Order => TerrainOrder::Asset,
            Self::Ranges | Self::Faces => TerrainOrder::Near,
            _ => TerrainOrder::Native,
        });
        app.insert_resource(*self)
            .insert_resource(if *self == Self::Ranges {
                FaceCulling::Enabled
            } else {
                FaceCulling::Disabled
            })
            .insert_resource(SectionCulling::Measure)
            .init_resource::<Capture>()
            .add_systems(Last, Self::deadline)
            .add_systems(
                Last,
                Epoch::sample.run_if(resource_exists::<voxel_assets::Blocks>),
            );
        // `passes` may already have registered the unique diagnostics plugin.
        if !app.is_plugin_added::<RenderDiagnosticsPlugin>() {
            app.add_plugins(RenderDiagnosticsPlugin);
        }
    }
}

impl Comparison {
    /// Measures throughput without background redraw timers or the refresh-rate cap in either layout.
    fn unlimit_presentation(
        mut window: Single<'_, '_, &mut Window, With<PrimaryWindow>>,
    ) {
        window.present_mode = bevy::window::PresentMode::AutoNoVsync;
    }

    /// Ends stalled runs even if scene loading or single-camera validation prevents sampling.
    fn deadline(
        time: Res<'_, Time<Real>>,
        mut exit: MessageWriter<'_, AppExit>,
    ) {
        if time.elapsed_secs() >= 360. {
            tracing::error!(
                "Terrain visibility benchmark exceeded its 360-second deadline"
            );
            exit.write(AppExit::error());
        }
    }
}

type PendingChunkMesh =
    (With<ChunkMeshes>, Or<(With<NeedsMesh>, With<MeshTask>)>);

/// Controls the real mesh layout during A/B runs, and waits for outstanding replacements.
#[derive(SystemParam)]
struct Layout<'w, 's> {
    facing: ResMut<'w, FaceCulling>,
    built: Query<'w, 's, (Entity, &'static ChunkMeshes)>,
    rebuilding: Query<'w, 's, (), PendingChunkMesh>,
}

impl Layout<'_, '_> {
    /// Switches chunks with directional geometry; both layouts settle before warmup or readback begins.
    fn ready(&mut self, cull: bool, commands: &mut Commands<'_, '_>) -> bool {
        let requested = if cull {
            FaceCulling::Enabled
        } else {
            FaceCulling::Disabled
        };
        if *self.facing == requested {
            return self.rebuilding.is_empty();
        }
        *self.facing = requested;
        for (id, meshes) in &self.built {
            if meshes.solid.is_some() || meshes.cutout.is_some() {
                commands.entity(id).insert(NeedsMesh);
            }
        }
        false
    }
}

/// Measurements and sample controls used by the in-window comparison.
#[derive(SystemParam)]
struct Readback<'w, 's> {
    stats: Res<'w, StreamingStats>,
    layout: Layout<'w, 's>,
    comparison: Res<'w, Comparison>,
    mode: ResMut<'w, SectionCulling>,
    order: ResMut<'w, TerrainOrder>,
    census: Option<Res<'w, SectionCensus>>,
    diagnostics: Res<'w, DiagnosticsStore>,
    device: Res<'w, RenderDevice>,
    window: Single<'w, 's, &'static Window, With<PrimaryWindow>>,
    options: Res<'w, ShaderOptions>,
    time: Res<'w, Time<Real>>,
    shader_clock: ResMut<'w, Time>,
    capture: Res<'w, Capture>,
}

/// Accumulates two samples per mode for each of the four viewpoints.
#[derive(Default)]
struct Epoch {
    index: usize,
    frame: usize,
    modes: [ModeSamples; 2],
}

/// Timings and the actual geometry submitted by one side of the comparison.
#[derive(Default)]
struct ModeSamples {
    timings: Timings,
    submitted: usize,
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
            if *read.comparison == Comparison::Faces
                && !read.layout.ready(cull, &mut commands)
            {
                return;
            }
            if epoch.index.is_multiple_of(4)
                && let Err(reason) = scene.place(pose)
            {
                tracing::error!(
                    "Cannot position the camera for {name}: {reason}"
                );
                exit.write(AppExit::error());
                return;
            }
            match *read.comparison {
                Comparison::Order => {
                    *read.order = if cull {
                        TerrainOrder::Near
                    } else {
                        TerrainOrder::Asset
                    }
                },
                Comparison::Ranges => {
                    *read.order = TerrainOrder::Near;
                    *read.layout.facing = if cull {
                        FaceCulling::Enabled
                    } else {
                        FaceCulling::Disabled
                    };
                },
                _ => {},
            }
            *read.mode = if cull || *read.comparison != Comparison::Sections {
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
        let [baseline, filtered] = &mut epoch.modes;
        let mode = if cull { filtered } else { baseline };
        let times = &mut mode.timings;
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
        if *read.comparison == Comparison::Ranges
            && read
                .device
                .features()
                .contains(WgpuFeatures::PIPELINE_STATISTICS_QUERY)
            && times.current_vertex_readbacks() < Self::FRAMES.div_ceil(2)
        {
            tracing::error!(
                "Only {} paired GPU vertex readbacks for {name} round {}",
                times.current_vertex_readbacks(),
                epoch.index % 4 + 1
            );
            exit.write(AppExit::error());
            return;
        }
        if *read.comparison != Comparison::Sections {
            let Some(census) = read.census.as_deref().filter(|s| s.sampled)
            else {
                tracing::error!("Missing directional census for {name}");
                exit.write(AppExit::error());
                return;
            };
            if pose == Viewpoint::Buried
                && census.triangles[0] != census.triangles[1]
            {
                tracing::error!(
                    "Buried camera lost directional terrain: {census:?}"
                );
                exit.write(AppExit::error());
                return;
            }
            mode.submitted = census.triangles[1];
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
            read.options.profile(),
            read.window.physical_width(),
            read.window.physical_height(),
            sample.sections,
            sample.triangles
        );
        let submitted = self.modes.each_ref().map(|m| m.submitted);
        if *read.comparison != Comparison::Sections {
            let [baseline, candidate] = submitted;
            let expect_equal = *read.comparison == Comparison::Order
                || pose == Viewpoint::Buried;
            if (expect_equal && candidate != baseline)
                || (!expect_equal && candidate >= baseline)
            {
                tracing::error!(
                    "Unexpected submitted triangle counts for {name}: {baseline} baseline, {candidate} candidate"
                );
                return false;
            }
            println!(
                "{name} submitted triangles (baseline, candidate): [{baseline}, {candidate}]"
            );
        }
        let labels = match *read.comparison {
            Comparison::Order => ["asset", "near"],
            Comparison::Ranges => ["full", "ranges"],
            Comparison::Faces => ["original-remesh", "directional-remesh"],
            _ => ["baseline", "cull"],
        };
        let mut vertices = [None; 2];
        for ((label, mut mode), result) in labels
            .into_iter()
            .zip(std::mem::take(&mut self.modes))
            .zip(&mut vertices)
        {
            let Ok(sample) = mode.timings.report(name, label) else {
                return false;
            };
            *result = sample;
        }
        if *read.comparison == Comparison::Ranges {
            if !read
                .device
                .features()
                .contains(WgpuFeatures::PIPELINE_STATISTICS_QUERY)
            {
                println!(
                    "{name}: device has no pipeline statistics; GPU vertex validation skipped"
                );
            } else if let [Some(full), Some(ranges)] = vertices {
                if let Err(reason) = Timings::check_vertices(
                    [full, ranges],
                    submitted,
                    pose == Viewpoint::Buried,
                ) {
                    tracing::error!(
                        "{name}: {reason}, GPU vertices {full} -> {ranges}, planned triangles {submitted:?}"
                    );
                    return false;
                }
            } else {
                tracing::error!(
                    "{name}: GPU vertex statistics missing from completed rounds"
                );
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
            .add_plugins(Comparison::Sections);
        app.update();
        assert!(app.should_exit().is_none());
        app.world_mut()
            .resource_mut::<Time<Real>>()
            .advance_by(Duration::from_secs(361));
        app.update();
        assert_eq!(app.should_exit(), Some(AppExit::error()));
    }
}
