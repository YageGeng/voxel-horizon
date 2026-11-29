//! Background meshing and swapping meshes into chunk entities.

use std::sync::Arc;

use bevy::asset::RenderAssetUsages;
use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use bevy::tasks::Task;
use bevy::tasks::futures::check_ready;
use voxel_assets::Blocks;
use voxel_chunk::{ChunkNeighborhood, ChunkPos};
use voxel_mesh::{ChunkMeshData, ChunkMesher, MeshBuffers, MeshScratch};
use voxel_render::{MeshBuffersExt, VoxelMaterials};

use crate::task::TaskOutcome;
use crate::translucent::SortTask;
use crate::{
    ChunkCoord, ChunkData, ChunkMap, ChunkPlanner, NeedsMesh, Retries,
    StreamingAnchor, StreamingConfig, StreamingStats, WorldFloor,
};

/// Meshing in progress for mesh generation `seq`.
#[derive(Component, Debug)]
pub struct MeshTask {
    /// Generation this task belongs to.
    pub seq: u32,
    /// The running task.
    pub task: Task<TaskOutcome<ChunkMeshData>>,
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

/// CPU copy of the translucent indices and quad centres, for re-sorting.
#[derive(Clone, Component, Debug)]
pub struct TranslucentQuads(pub MeshBuffers);

/// A chunk that may be ready to mesh.
type MeshCandidate<'a> =
    (Entity, &'a ChunkCoord, &'a ChunkData, Option<&'a MeshSeq>);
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
);

/// World state needed to start meshing.
#[derive(SystemParam)]
pub(crate) struct MeshContext<'w, 's> {
    map: Res<'w, ChunkMap>,
    blocks: Res<'w, Blocks>,
    config: Res<'w, StreamingConfig>,
    floor: Res<'w, WorldFloor>,
    planner: Res<'w, ChunkPlanner>,
    loaded: Query<'w, 's, &'static ChunkData>,
    anchors: Query<'w, 's, &'static GlobalTransform, With<StreamingAnchor>>,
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
        eye: Vec3,
    ) -> Task<TaskOutcome<ChunkMeshData>> {
        let registry = Arc::clone(&self.blocks.0);
        let local_eye = eye - pos.origin().as_vec3();
        let span = tracing::debug_span!("mesh", chunk = ?pos.0);
        TaskOutcome::spawn(span, move || {
            let mut data = MeshScratch::with_thread_local(|scratch| {
                ChunkMesher {
                    registry: &registry,
                    neighborhood: &hood,
                    scratch,
                }
                .build()
            });
            data.translucent.sort_back_to_front(local_eye);
            data
        })
    }

    /// Anchor position, for sorting translucent faces.
    fn eye(&self) -> Vec3 {
        self.anchors
            .iter()
            .next()
            .map_or(Vec3::ZERO, GlobalTransform::translation)
    }
}

/// Everything finishing a mesh task touches: commands, mesh assets,
/// materials and statistics.
#[derive(SystemParam)]
pub(crate) struct MeshAssets<'w, 's> {
    commands: Commands<'w, 's>,
    meshes: ResMut<'w, Assets<Mesh>>,
    materials: Res<'w, VoxelMaterials>,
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
        outcome: TaskOutcome<ChunkMeshData>,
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
        self.install(entity, old, data);
        true
    }

    /// Swaps both layers' meshes into the chunk's children and refreshes
    /// the translucent sort data.
    fn install(
        &mut self,
        entity: Entity,
        old: ChunkMeshes,
        data: ChunkMeshData,
    ) {
        let ChunkMeshData { solid, translucent } = data;
        let quads = MeshBuffers::builder()
            .indices(translucent.indices.clone())
            .quad_centers(translucent.quad_centers.clone())
            .build();
        let solid = self.swap(entity, old.solid, solid, false);
        let translucent = self.swap(entity, old.translucent, translucent, true);
        let mut chunk = self.commands.entity(entity);
        // Sorts started before this mesh carry its predecessor's quads;
        // dropping them cancels the tasks so they cannot overwrite it.
        chunk
            .insert(ChunkMeshes { solid, translucent })
            .remove::<SortTask>();
        if translucent.is_some() {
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
        buffers: MeshBuffers,
        translucent: bool,
    ) -> Option<Entity> {
        if buffers.is_empty() {
            if let Some(child) = child {
                self.commands.entity(child).despawn();
            }
            return None;
        }
        // Translucent meshes keep a main-world copy so their indices can be
        // re-sorted in place as the camera moves.
        let (material, usage) = if translucent {
            (
                self.materials.translucent.clone(),
                RenderAssetUsages::RENDER_WORLD | RenderAssetUsages::MAIN_WORLD,
            )
        } else {
            (
                self.materials.solid.clone(),
                RenderAssetUsages::RENDER_WORLD,
            )
        };
        let mesh = Mesh3d(self.meshes.add(buffers.into_mesh(usage)));
        match child {
            Some(child) => {
                self.commands.entity(child).insert(mesh);
                Some(child)
            }
            None => Some(
                self.commands
                    .spawn((mesh, MeshMaterial3d(material), ChildOf(chunk)))
                    .id(),
            ),
        }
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
        if free == 0 {
            return;
        }
        let anchor = context.planner.anchor.unwrap_or_default();
        let radius = context.config.radius as f32;
        // Cheap filtering and ordering first; neighbourhood snapshots (26
        // lookups and Arc clones each) are built only for chunks that will
        // actually start, nearest first.
        let mut nearest: Vec<_> = candidates
            .iter()
            .filter(|(_, coord, ..)| context.planner.within(coord.0, radius))
            .map(|(entity, coord, data, seq)| {
                (coord.0.distance_sq(anchor), entity, coord.0, data, seq)
            })
            .collect();
        nearest.sort_unstable_by_key(|c| c.0);
        let ready =
            nearest
                .into_iter()
                .filter_map(|(_, entity, pos, data, seq)| {
                    Some((entity, pos, seq, context.neighborhood(pos, data)?))
                });
        let eye = context.eye();
        for (entity, pos, seq, hood) in ready.take(free) {
            let seq = seq.map_or(0, |s| s.0).wrapping_add(1);
            let task = context.task(pos, hood, eye);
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
        for (entity, coord, mut task, seq, meshes, retries) in &mut tasks {
            if swaps >= assets.config.mesh_swaps_per_frame {
                break;
            }
            let Some(outcome) = check_ready(&mut task.task) else {
                continue;
            };
            assets.commands.entity(entity).remove::<MeshTask>();
            if task.seq != seq.0 {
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
