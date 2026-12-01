//! Background meshing and swapping meshes into chunk entities.

use std::sync::Arc;

use crate::drops::ChunkIllumination;
use bevy::asset::RenderAssetUsages;
use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use bevy::tasks::Task;
use bevy::tasks::futures::check_ready;
use voxel_assets::Blocks;
use voxel_chunk::{ChunkNeighborhood, ChunkPos, SkyNeighborhood};
use voxel_mesh::{
    CellLights, ChunkMeshData, ChunkMesher, MeshBuffers, MeshScratch,
};
use voxel_render::{MeshBuffersExt, VoxelMaterials, WaterRegion};

use crate::components::AnchorEye;
use crate::task::TaskOutcome;
use crate::translucent::SortTask;
use crate::visibility::{SectionGraph, SectionPortals, TerrainSlice};
use crate::{
    ChunkCoord, ChunkData, ChunkMap, ChunkPlanner, NeedsMesh, Retries,
    StreamingConfig, StreamingStats, WorldFloor,
};

/// Meshing in progress for mesh generation `seq`.
#[derive(Component, Debug)]
pub struct MeshTask {
    /// Generation this task belongs to.
    pub seq: u32,
    /// The running task.
    pub task: Task<TaskOutcome<BuiltMeshes>>,
}

/// A chunk's finished meshes, assembled and compressed on a worker.
#[derive(Debug, typed_builder::TypedBuilder)]
pub struct BuiltMeshes {
    /// Boundary connectivity from the same worker snapshot, when requested.
    #[builder(default)]
    pub(crate) portals: Option<SectionPortals>,
    /// Optional incident-light samples built only for chunks containing visible item entities.
    #[builder(default)]
    pub lights: Option<CellLights>,
    /// Opaque and cutout mesh; `None` when the chunk shows none.
    #[builder(default)]
    pub solid: Option<Mesh>,
    /// Blended mesh; `None` when the chunk shows none.
    #[builder(default)]
    pub translucent: Option<Mesh>,
    /// Translucent indices and quad centres, kept for re-sorting; `None`
    /// when the chunk is too far away to be re-sorted.
    #[builder(default)]
    pub quads: Option<MeshBuffers>,
    /// Optical volumes generated from the same snapshot as the visible faces.
    #[builder(default)]
    pub water: Option<WaterRegion>,
}

impl BuiltMeshes {
    /// Builds both layers' meshes. Solid meshes live in the render world
    /// only. Translucent meshes of `resortable` chunks also keep a
    /// main-world copy and their quads, so their indices can be re-sorted
    /// in place as the camera moves; farther ones need neither.
    ///
    /// ponytail: Bevy re-uploads the whole mesh when its indices change;
    /// an index-only upload needs a custom render-world buffer.
    fn new(
        data: ChunkMeshData,
        resortable: bool,
        lights: Option<CellLights>,
        portals: Option<SectionPortals>,
    ) -> Self {
        let ChunkMeshData {
            solid,
            mut translucent,
            water,
        } = data;
        let quads = (resortable && !translucent.is_empty()).then(|| {
            // Retained buffers drop the worker scratch's spare capacity.
            translucent.positions.shrink_to_fit();
            translucent.indices.shrink_to_fit();
            let mut centers = std::mem::take(&mut translucent.quad_centers);
            centers.shrink_to_fit();
            MeshBuffers::builder()
                .indices(translucent.indices.clone())
                .quad_centers(centers)
                .build()
        });
        let translucent_usage = if quads.is_some() {
            RenderAssetUsages::RENDER_WORLD | RenderAssetUsages::MAIN_WORLD
        } else {
            RenderAssetUsages::RENDER_WORLD
        };
        let build = |buffers: MeshBuffers, usage| {
            (!buffers.is_empty()).then(|| buffers.into_mesh(usage))
        };
        Self::builder()
            .portals(portals)
            .lights(lights)
            .solid(build(solid, RenderAssetUsages::RENDER_WORLD))
            .translucent(build(translucent, translucent_usage))
            .quads(quads)
            .water((!water.is_empty()).then(|| WaterRegion::from(water)))
            .build()
    }
}

/// Latest mesh generation requested for a chunk.
#[derive(Clone, Copy, Component, Debug, Default)]
pub struct MeshSeq(pub u32);

/// Child entities drawing a chunk; present once it was meshed.
#[derive(Clone, Copy, Component, Debug, Default)]
pub struct ChunkMeshes {
    /// Opaque and cutout mesh.
    pub solid: Option<Entity>,
    /// Blended mesh.
    pub translucent: Option<Entity>,
}

/// CPU copy of the translucent indices and quad centres, for re-sorting;
/// present only on chunks meshed within [`SortTask`]'s range.
#[derive(Clone, Component, Debug)]
pub struct TranslucentQuads(pub MeshBuffers);

/// A chunk that may be ready to mesh.
type MeshCandidate<'a> = (
    Entity,
    &'a ChunkCoord,
    &'a ChunkData,
    Option<&'a MeshSeq>,
    Has<ChunkIllumination>,
);
/// Chunks flagged for meshing with no task running.
type MeshCandidateFilter = (With<NeedsMesh>, Without<MeshTask>);
/// A chunk with a mesh task whose result may be ready.
type FinishedMesh<'a> = (
    Entity,
    &'a ChunkCoord,
    &'a mut MeshTask,
    &'a MeshSeq,
    Option<&'a ChunkMeshes>,
    Option<&'a Retries>,
    Has<NeedsMesh>,
);

/// World state needed to start meshing.
#[derive(SystemParam)]
pub(crate) struct MeshContext<'w, 's> {
    graph: Option<Res<'w, SectionGraph>>,
    sky: Res<'w, crate::sky::SkyColumns>,
    map: Res<'w, ChunkMap>,
    blocks: Res<'w, Blocks>,
    config: Res<'w, StreamingConfig>,
    floor: Res<'w, WorldFloor>,
    planner: Res<'w, ChunkPlanner>,
    loaded: Query<'w, 's, &'static ChunkData>,
    anchor: AnchorEye<'w, 's>,
}

impl MeshContext<'_, '_> {
    /// Snapshot of `pos` and its neighbours, or `None` while an in-world
    /// neighbour has no data yet.
    fn neighborhood(
        &self,
        pos: ChunkPos,
        center: &ChunkData,
    ) -> Option<ChunkNeighborhood> {
        let mut hood = ChunkNeighborhood::new(Arc::clone(&center.0));
        for (offset, n) in pos.neighbors() {
            if n.0.y < ChunkPos::MIN_Y {
                hood.insert(offset, Arc::clone(&self.floor.0));
                continue;
            }
            if !n.in_world() {
                continue;
            }
            let data =
                self.map.0.get(&n).and_then(|e| self.loaded.get(*e).ok())?;
            hood.insert(offset, Arc::clone(&data.0));
        }
        Some(hood)
    }

    /// Starts meshing `hood` (the chunk at `pos`) on a worker; the
    /// translucent faces come back sorted for a camera at `eye`.
    fn task(
        &self,
        pos: ChunkPos,
        hood: ChunkNeighborhood,
        sky: SkyNeighborhood,
        eye: Vec3,
        needs_light: bool,
    ) -> Task<TaskOutcome<BuiltMeshes>> {
        let registry = Arc::clone(&self.blocks.0);
        let scan_portals = self
            .graph
            .as_ref()
            .is_some_and(|graph| graph.needs_scan(pos));
        let local_eye = eye - pos.origin().as_vec3();
        let resortable = SortTask::in_range(pos, eye);
        let span = tracing::debug_span!("mesh", chunk = ?pos.0);
        TaskOutcome::spawn(span, move || {
            let mut lights = needs_light.then(CellLights::default);
            let mut data = MeshScratch::with_thread_local(|scratch| {
                let mesher = ChunkMesher {
                    registry: &registry,
                    neighborhood: &hood,
                    scratch,
                };
                match &mut lights {
                    Some(cells) => {
                        mesher.build_with_cell_lights(pos, &sky, cells)
                    }
                    None => mesher.build_with_sky(pos, &sky),
                }
            });
            data.translucent.sort_back_to_front(local_eye);
            // Assemble and compress on the worker; the main thread only
            // adds the finished meshes.
            let portals = scan_portals.then(|| {
                SectionPortals::scan(hood.center(), |id| {
                    registry.state(id).is_full_occluder()
                })
            });
            BuiltMeshes::new(data, resortable, lights, portals)
        })
    }
}

/// Everything finishing a mesh task touches: commands, mesh assets,
/// materials and statistics.
#[derive(SystemParam)]
pub(crate) struct MeshAssets<'w, 's> {
    commands: Commands<'w, 's>,
    meshes: ResMut<'w, Assets<Mesh>>,
    materials: Res<'w, VoxelMaterials>,
    graph: Option<ResMut<'w, SectionGraph>>,
    stats: ResMut<'w, StreamingStats>,
    config: Res<'w, StreamingConfig>,
}

impl MeshAssets<'_, '_> {
    /// Handles a finished task of chunk `entity`: installs the meshes,
    /// or retries a panicked task once. Returns whether meshes changed.
    fn finish(
        &mut self,
        entity: Entity,
        pos: ChunkPos,
        retried: u8,
        old: ChunkMeshes,
        outcome: TaskOutcome<BuiltMeshes>,
    ) -> bool {
        let data = match outcome.value {
            Ok(data) => data,
            Err(message) if retried < 1 => {
                tracing::warn!(
                    "chunk {:?} meshing panicked, retrying: {}",
                    pos.0,
                    message
                );
                self.commands.entity(entity).insert((NeedsMesh, Retries(1)));
                return false;
            }
            Err(message) => {
                tracing::warn!(
                    "chunk {:?} meshing failed twice, skipping: {}",
                    pos.0,
                    message
                );
                return false;
            }
        };
        self.stats.record_mesh(outcome.elapsed);
        if outcome.elapsed > StreamingStats::SLOW_TASK {
            tracing::warn!(
                "chunk {:?} meshing took {} ms",
                pos.0,
                outcome.elapsed.as_millis()
            );
        }
        // Empty and optical-only results still publish chunk state, but swap no render mesh.
        let swaps_mesh = old.solid.is_some()
            || old.translucent.is_some()
            || data.solid.is_some()
            || data.translucent.is_some();
        self.install(entity, pos, old, data);
        swaps_mesh
    }

    /// Swaps both layers' meshes into the chunk's children and refreshes
    /// the translucent sort data.
    fn install(
        &mut self,
        entity: Entity,
        pos: ChunkPos,
        old: ChunkMeshes,
        built: BuiltMeshes,
    ) {
        let BuiltMeshes {
            solid,
            translucent,
            quads,
            water,
            lights,
            portals,
        } = built;
        if let (Some(graph), Some(portals)) = (&mut self.graph, portals) {
            graph.set(pos, portals);
        }
        let tracked = self.graph.as_ref().map(|_| pos);
        let solid = self.swap(entity, old.solid, solid, false, tracked);
        let translucent =
            self.swap(entity, old.translucent, translucent, true, tracked);
        let mut chunk = self.commands.entity(entity);
        if let Some(cells) = lights {
            chunk.insert(ChunkIllumination(Some(cells)));
        }
        if let Some(water) = water {
            chunk.insert(water);
        } else {
            chunk.remove::<WaterRegion>();
        }
        // Sorts started before this mesh carry its predecessor's quads;
        // dropping them cancels the tasks so they cannot overwrite it.
        chunk
            .insert(ChunkMeshes { solid, translucent })
            .remove::<SortTask>();
        // Quads exist exactly when a re-sortable translucent mesh does.
        if let Some(quads) = quads {
            chunk.insert(TranslucentQuads(quads));
        } else {
            chunk.remove::<TranslucentQuads>();
        }
    }

    /// Points one layer's child at a new mesh, spawning or despawning
    /// the child as the layer gains or loses faces.
    fn swap(
        &mut self,
        chunk: Entity,
        child: Option<Entity>,
        mesh: Option<Mesh>,
        translucent: bool,
        tracked: Option<ChunkPos>,
    ) -> Option<Entity> {
        let Some(mesh) = mesh else {
            if let Some(child) = child {
                self.commands.entity(child).despawn();
            }
            return None;
        };
        let material = if translucent {
            self.materials.translucent.clone()
        } else {
            self.materials.solid.clone()
        };
        let slice = tracked.map(|pos| TerrainSlice {
            pos,
            triangles: mesh.indices().map_or(0, |indices| indices.len() / 3),
        });
        let mesh = Mesh3d(self.meshes.add(mesh));
        let mut entity = match child {
            Some(child) => {
                let mut entity = self.commands.entity(child);
                entity.insert(mesh);
                entity
            }
            None => self.commands.spawn((
                mesh,
                MeshMaterial3d(material),
                ChildOf(chunk),
            )),
        };
        if let Some(slice) = slice {
            entity.insert(slice);
        }
        Some(entity.id())
    }
}

impl MeshTask {
    /// Starts meshing chunks within the view radius that are flagged
    /// [`NeedsMesh`] and whose neighbours are all loaded, nearest first, up
    /// to `max_in_flight` running tasks. Chunks already meshing keep their
    /// flag and are retried when done.
    pub(crate) fn dispatch(
        mut commands: Commands<'_, '_>,
        candidates: Query<'_, '_, MeshCandidate<'_>, MeshCandidateFilter>,
        running: Query<'_, '_, (), With<MeshTask>>,
        context: MeshContext<'_, '_>,
    ) {
        let free = context
            .config
            .max_in_flight
            .saturating_sub(running.iter().count());
        let meshable = context.sky.meshable();
        if free == 0 || meshable.is_empty() {
            return;
        }
        let anchor = context.planner.anchor.unwrap_or_default();
        let radius = context.config.radius as f32;
        // Cheap filtering and ordering first; neighbourhood snapshots (26
        // lookups and Arc clones each) are built only for chunks that will
        // actually start, nearest first.
        let mut nearest: Vec<_> = candidates
            .iter()
            .filter(|(_, coord, ..)| {
                context.planner.within(coord.0, radius)
                    && meshable.contains(&coord.0.0.xz())
            })
            .map(|(entity, coord, data, seq, lit)| {
                (coord.0.distance_sq(anchor), entity, coord.0, data, seq, lit)
            })
            .collect();
        nearest.sort_unstable_by_key(|c| c.0);
        let ready = nearest.into_iter().filter_map(
            |(_, entity, pos, data, seq, lit)| {
                Some((entity, pos, seq, context.neighborhood(pos, data)?, lit))
            },
        );
        let eye = context.anchor.eye().unwrap_or_default();
        for (entity, pos, seq, hood, lit) in ready.take(free) {
            let sky = context.sky.snapshot(pos.0.xz());
            let seq = seq.map_or(0, |s| s.0).wrapping_add(1);
            let task = context.task(pos, hood, sky, eye, lit);
            commands
                .entity(entity)
                .remove::<NeedsMesh>()
                .insert((MeshTask { seq, task }, MeshSeq(seq)));
        }
    }

    /// Hands finished meshes to [`MeshAssets::finish`], at most
    /// `mesh_swaps_per_frame` per frame; results of an outdated
    /// generation are dropped.
    pub(crate) fn apply(
        mut tasks: Query<'_, '_, FinishedMesh<'_>>,
        mut assets: MeshAssets<'_, '_>,
    ) {
        let mut swaps = 0;
        for (entity, coord, mut task, seq, meshes, retries, dirty) in &mut tasks
        {
            if swaps >= assets.config.mesh_swaps_per_frame {
                break;
            }
            let Some(outcome) = check_ready(&mut task.task) else {
                continue;
            };
            assets.commands.entity(entity).remove::<MeshTask>();
            if dirty || task.seq != seq.0 {
                assets.stats.stale_dropped += 1;
                continue;
            }
            let old = meshes.copied().unwrap_or_default();
            let retried = retries.map_or(0, |r| r.0);
            if assets.finish(entity, coord.0, retried, old, outcome) {
                swaps += 1;
            }
        }
    }
}
