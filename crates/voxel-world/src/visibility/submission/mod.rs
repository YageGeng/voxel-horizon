//! Orders terrain in the main camera's opaque and cutout draw lists before Bevy prepares instances.
mod draw;
mod order;
use draw::DrawTerrain;
use order::BinOrder;
use voxel_render::IndexRuns;

use bevy::{
    asset::UntypedAssetId,
    core_pipeline::core_3d::{AlphaMask3d, Opaque3d},
    platform::collections::HashMap,
    prelude::*,
    render::{
        ExtractSchedule, MainWorld, Render, RenderApp, RenderSystems,
        batching::sort_binned_render_phase,
        render_phase::{
            AddRenderCommand, BinnedPhaseItem, BinnedRenderPhaseType,
            DrawFunctionId, DrawFunctions, ViewBinnedRenderPhases,
        },
        view::NoIndirectDrawing,
    },
};

/// Submission strategy for the streaming camera's opaque and cutout terrain.
#[derive(Resource, Default, Clone, Copy, Debug, PartialEq, Eq)]
pub enum TerrainOrder {
    /// Let the game select a backend during startup, before it creates world cameras.
    Automatic,
    /// Use the platform's regular Bevy batching and indirect draws.
    #[default]
    Native,
    /// Emit direct batches in Bevy's normal order for a controlled timing reference.
    Asset,
    /// Emit direct terrain batches from near to far.
    Near,
}

impl Plugin for TerrainOrder {
    /// Installs per-view ordering after Bevy's bin sort and before instance preparation.
    fn build(&self, app: &mut App) {
        app.init_resource::<ViewTerrain>()
            .insert_resource(*self)
            .add_observer(Self::configure);
        if let Some(render) = app.get_sub_app_mut(RenderApp) {
            render
                .init_resource::<ViewTerrain>()
                .add_render_command::<Opaque3d, DrawTerrain>()
                .add_render_command::<AlphaMask3d, DrawTerrain>()
                .add_systems(ExtractSchedule, ViewTerrain::extract)
                .add_systems(
                    Render,
                    (
                        ViewTerrain::order::<Opaque3d>
                            .after(sort_binned_render_phase::<Opaque3d>),
                        ViewTerrain::order::<AlphaMask3d>
                            .after(sort_binned_render_phase::<AlphaMask3d>),
                    )
                        .in_set(RenderSystems::PhaseSort),
                );
        }
    }
}

impl TerrainOrder {
    /// Select the backend before the view is first extracted; Bevy retains preprocessing buffers per view.
    fn configure(
        view: On<'_, '_, Add<Camera>>,
        world_cameras: Query<
            '_,
            '_,
            (),
            (With<Camera3d>, With<voxel_render::CameraEnvironment>),
        >,
        order: Res<'_, Self>,
        mut commands: Commands<'_, '_>,
    ) {
        if matches!(*order, Self::Asset | Self::Near)
            && world_cameras.contains(view.entity)
        {
            commands.entity(view.entity).insert(NoIndirectDrawing);
        }
    }
}

/// The two Bevy phases use different bin types but share the same ordering and draw policy.
trait TerrainPhase: BinnedPhaseItem {
    /// Identifies the unique terrain mesh represented by this bin.
    fn asset(bin: &Self::BinKey) -> UntypedAssetId;
    /// Selects the render command without changing the material or pipeline.
    fn redirect(
        batch: &Self::BatchSetKey,
        draw: DrawFunctionId,
    ) -> Option<Self::BatchSetKey>;
}

impl TerrainPhase for Opaque3d {
    /// Reads the mesh identity from the phase key.
    fn asset(bin: &Self::BinKey) -> UntypedAssetId {
        bin.asset_id
    }
    /// Allows rebinning a partial draw in this phase.
    fn redirect(
        batch: &Self::BatchSetKey,
        draw: DrawFunctionId,
    ) -> Option<Self::BatchSetKey> {
        (batch.draw_function != draw).then(|| Self::BatchSetKey {
            draw_function: draw,
            ..batch.clone()
        })
    }
}

impl TerrainPhase for AlphaMask3d {
    /// Reads the mesh identity from the phase key.
    fn asset(bin: &Self::BinKey) -> UntypedAssetId {
        bin.asset_id
    }
    /// Allows rebinning a partial draw in this phase.
    fn redirect(
        batch: &Self::BatchSetKey,
        draw: DrawFunctionId,
    ) -> Option<Self::BatchSetKey> {
        (batch.draw_function != draw).then(|| Self::BatchSetKey {
            draw_function: draw,
            ..batch.clone()
        })
    }
}

/// One terrain asset's sort key and, when useful, its partial index draw.
pub(super) struct DrawSlice {
    pub(super) distance: u32,
    pub(super) indices: Option<IndexRuns>,
}

/// The eye and its directional mesh submissions belong to the same extracted frame.
#[derive(Default)]
pub(super) struct CameraDraws {
    pub(super) eye: Vec3,
    pub(super) meshes: HashMap<UntypedAssetId, DrawSlice>,
}

/// Reused camera-local plans. Mesh assets are unique to their owning section.
#[derive(Resource, Default)]
pub(super) struct ViewTerrain {
    pub(super) views: HashMap<Entity, CameraDraws>,
    pub(super) near: bool,
}

impl ViewTerrain {
    /// Swaps the two frame maps; both worlds keep their allocations under pipelined rendering.
    fn extract(mut current: ResMut<'_, Self>, mut main: ResMut<'_, MainWorld>) {
        std::mem::swap(&mut *current, &mut *main.resource_mut::<Self>());
    }

    /// Routes partial draws through the terrain command and orders the bins Bevy actually submits.
    fn order<P: TerrainPhase>(
        current: Res<'_, Self>,
        functions: Res<'_, DrawFunctions<P>>,
        mut phases: ResMut<'_, ViewBinnedRenderPhases<P>>,
        mut orders: Local<'_, HashMap<Entity, (Vec3, BinOrder)>>,
    ) {
        orders.retain(|id, _| current.near && current.views.contains_key(id));
        if current.views.is_empty() {
            return;
        }
        let draw = functions.read().id::<DrawTerrain>();
        for (view, phase) in &mut phases.0 {
            if view.auxiliary_entity.is_some() || view.subview_index != 0 {
                continue;
            }
            let Some(draws) = current.views.get(&view.main_entity.id()) else {
                continue;
            };
            if draws.meshes.is_empty() {
                continue;
            }
            // Rebin a unique terrain mesh only the first time it needs a partial draw. Using the
            // phase API keeps its entity cache valid through remeshing, removal and pipeline changes.
            let mut changed = Vec::new();
            for ((batch, bin), instances) in &phase.batchable_meshes {
                if draws
                    .meshes
                    .get(&P::asset(bin))
                    .is_some_and(|d| d.indices.is_some())
                    && instances.entities().len() == 1
                    && let Some((&entity, &input)) =
                        instances.entities().first()
                    && let Some(batch) = P::redirect(batch, draw)
                {
                    changed.push((entity, input, batch, bin.clone()));
                }
            }
            for (entity, input, batch, bin) in changed {
                phase.remove(entity);
                phase.add(
                    batch,
                    bin,
                    (Entity::PLACEHOLDER, entity),
                    input,
                    BinnedRenderPhaseType::BatchableMesh,
                );
            }
            if current.near {
                let bins = &mut phase.batchable_meshes;
                let (eye, order) = orders
                    .entry(view.main_entity.id())
                    .or_insert_with(|| (draws.eye, BinOrder::default()));
                let distance =
                    |id| draws.meshes.get(&id).map_or(u32::MAX, |d| d.distance);
                let moved = *eye != draws.eye;
                *eye = draws.eye;
                let swaps = order.swaps(
                    bins.keys().map(|(_, bin)| P::asset(bin)),
                    distance,
                    moved,
                );
                for &(a, b) in swaps {
                    bins.swap_indices(a, b);
                }
            }
        }
    }
}
