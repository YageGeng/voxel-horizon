//! Re-sorting translucent faces as the camera moves.

use bevy::mesh::Indices;
use bevy::prelude::*;
use bevy::tasks::Task;
use bevy::tasks::futures::check_ready;
use voxel_mesh::MeshBuffers;

use voxel_chunk::ChunkPos;

use crate::components::AnchorEye;
use crate::mesh::{ChunkMeshes, MeshSeq, TranslucentQuads};
use crate::task::TaskOutcome;
use crate::{ChunkCoord, NeedsMesh};

/// A running back-to-front sort for mesh generation `seq`.
#[derive(Component, Debug)]
pub struct SortTask {
    /// Mesh generation the sorted quads came from.
    pub seq: u32,
    /// The running sort.
    pub task: Task<TaskOutcome<MeshBuffers>>,
}

impl SortTask {
    /// Chunks within this distance (in chunks) of the camera are re-sorted.
    const RESORT_RADIUS: i32 = 2;

    /// Whether chunk `pos` is close enough to a camera at `eye` to be
    /// re-sorted.
    pub(crate) fn in_range(pos: ChunkPos, eye: Vec3) -> bool {
        let (anchor, _) = ChunkPos::from_world(eye.floor().as_ivec3());
        (pos.0 - anchor.0).abs().max_element() <= SortTask::RESORT_RADIUS
    }

    /// When the anchor enters another block cell, re-sorts translucent
    /// faces of nearby chunks on worker threads. Nearby chunks meshed while
    /// far away have no re-sortable copy and are remeshed instead.
    pub(crate) fn start(
        mut commands: Commands<'_, '_>,
        anchor: AnchorEye<'_, '_>,
        chunks: Query<
            '_,
            '_,
            (
                Entity,
                &ChunkCoord,
                &ChunkMeshes,
                Option<&TranslucentQuads>,
                &MeshSeq,
            ),
        >,
        mut last_cell: Local<'_, Option<IVec3>>,
    ) {
        let Some(eye) = anchor.eye() else {
            return;
        };
        let cell = eye.floor().as_ivec3();
        if *last_cell == Some(cell) {
            return;
        }
        *last_cell = Some(cell);
        for (entity, coord, meshes, quads, seq) in &chunks {
            if !SortTask::in_range(coord.0, eye) {
                continue;
            }
            let Some(quads) = quads else {
                // ponytail: chunks that leave the range keep their copy
                // until remeshed or unloaded.
                if meshes.translucent.is_some() {
                    commands.entity(entity).insert(NeedsMesh);
                }
                continue;
            };
            let mut buffers = quads.0.clone();
            let local_eye = eye - coord.0.origin().as_vec3();
            let span = tracing::debug_span!("sort", chunk = ?coord.0 .0);
            let task = TaskOutcome::spawn(span, move || {
                buffers.sort_back_to_front(local_eye);
                buffers
            });
            // Replacing an older sort drops (cancels) it.
            commands
                .entity(entity)
                .insert(SortTask { seq: seq.0, task });
        }
    }

    /// Writes finished sorts into the translucent mesh indices, unless the
    /// chunk was remeshed meanwhile.
    pub(crate) fn apply(
        mut commands: Commands<'_, '_>,
        mut sorts: Query<
            '_,
            '_,
            (
                Entity,
                &mut SortTask,
                &MeshSeq,
                &ChunkMeshes,
                &mut TranslucentQuads,
            ),
        >,
        handles: Query<'_, '_, &Mesh3d>,
        mut meshes: ResMut<'_, Assets<Mesh>>,
    ) {
        for (entity, mut sort, seq, children, mut quads) in &mut sorts {
            let Some(outcome) = check_ready(&mut sort.task) else {
                continue;
            };
            commands.entity(entity).remove::<SortTask>();
            let (Ok(sorted), true) = (outcome.value, sort.seq == seq.0) else {
                continue;
            };
            let mesh = children
                .translucent
                .and_then(|child| handles.get(child).ok())
                .and_then(|handle| meshes.get_mut(&handle.0));
            if let Some(mut mesh) = mesh {
                // Keep the mesh's index width, narrowing straight from the
                // sorted indices (one allocation). They address at most
                // 65,535 vertices here, so `as u16` is lossless.
                let indices = if matches!(mesh.indices(), Some(Indices::U16(_)))
                {
                    Indices::U16(
                        sorted.indices.iter().map(|&i| i as u16).collect(),
                    )
                } else {
                    Indices::U32(sorted.indices.clone())
                };
                mesh.insert_indices(indices);
                quads.0 = sorted;
            }
        }
    }
}
