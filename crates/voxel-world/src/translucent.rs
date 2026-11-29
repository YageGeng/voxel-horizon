//! Re-sorting translucent faces as the camera moves.

use bevy::mesh::Indices;
use bevy::prelude::*;
use bevy::tasks::Task;
use bevy::tasks::futures::check_ready;
use voxel_mesh::MeshBuffers;

use crate::mesh::{ChunkMeshes, MeshSeq, TranslucentQuads};
use crate::task::TaskOutcome;
use crate::{ChunkCoord, StreamingAnchor};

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

    /// When the anchor enters another block cell, re-sorts translucent
    /// faces of nearby chunks on worker threads.
    pub(crate) fn start(
        mut commands: Commands<'_, '_>,
        anchors: Query<'_, '_, &GlobalTransform, With<StreamingAnchor>>,
        chunks: Query<
            '_,
            '_,
            (Entity, &ChunkCoord, &TranslucentQuads, &MeshSeq),
        >,
        mut last_cell: Local<'_, Option<IVec3>>,
    ) {
        let Some(eye) = anchors.iter().next().map(GlobalTransform::translation)
        else {
            return;
        };
        let cell = eye.floor().as_ivec3();
        if *last_cell == Some(cell) {
            return;
        }
        *last_cell = Some(cell);
        let (anchor, _) = voxel_chunk::ChunkPos::from_world(cell);
        for (entity, coord, quads, seq) in &chunks {
            let d = (coord.0.0 - anchor.0).abs();
            if d.max_element() > SortTask::RESORT_RADIUS {
                continue;
            }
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
                mesh.insert_indices(Indices::U32(sorted.indices.clone()));
                quads.0 = sorted;
            }
        }
    }
}
