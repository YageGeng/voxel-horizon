//! Re-sorting translucent faces as the camera moves.
mod quads;
pub use quads::TranslucentQuads;

use bevy::ecs::{change_detection::Tick, query::QueryItem};
use bevy::prelude::*;
use bevy::tasks::Task;
use bevy::tasks::futures::check_ready;
use voxel_mesh::MeshBuffers;

use voxel_chunk::ChunkPos;

use crate::eye::RenderAnchor;
use crate::mesh::{ChunkMeshes, MeshSeq, MeshTask};
use voxel_world::{ChunkCoord, ChunkMap, NeedsMesh, TaskOutcome};

/// A running back-to-front sort for mesh generation `seq`.
#[derive(Component, Debug)]
pub struct SortTask {
    /// Mesh generation the sorted quads came from.
    pub seq: u32,
    /// The running sort.
    pub task: Task<TaskOutcome<MeshBuffers>>,
}

/// The previous published geometry can be sorted again while readers keep the current order.
#[derive(Component, Default)]
pub(crate) struct SortWorkspace {
    spare: Option<MeshBuffers>,
    pending_eye: Option<Vec3>,
    /// External edits to the public quad component invalidate any recycled geometry.
    source_tick: Option<Tick>,
}

/// An installed translucent mesh still needs a range and ordering check at the current eye.
#[derive(Component, Default)]
#[component(storage = "SparseSet")]
pub(crate) struct CheckTranslucentOrder;

/// Chunk state needed to start a reorder or request a nearby translucent remesh.
type SortCandidate<'a> = (
    Entity,
    &'a ChunkCoord,
    &'a ChunkMeshes,
    Option<(Ref<'a, TranslucentQuads>, &'a mut SortWorkspace)>,
    &'a MeshSeq,
    Has<SortTask>,
);

/// A running sort and the published state that must still match when it completes.
type FinishingSort<'a> = (
    Entity,
    &'a mut SortTask,
    &'a MeshSeq,
    &'a ChunkMeshes,
    &'a mut TranslucentQuads,
    &'a mut SortWorkspace,
    &'a ChunkCoord,
);

impl SortTask {
    /// Chunks within this distance (in chunks) of the camera are re-sorted.
    const RESORT_RADIUS: i32 = 2;

    /// Whether chunk `pos` is close enough to a camera at `eye` to be
    /// re-sorted.
    pub(crate) fn in_range(pos: ChunkPos, eye: Vec3) -> bool {
        let (anchor, _) = ChunkPos::from_world(eye.floor().as_ivec3());
        (pos.0 - anchor.0).abs().max_element() <= SortTask::RESORT_RADIUS
    }

    /// Moves one writable buffer to a worker. The published quads remain readable throughout the job.
    fn new(
        seq: u32,
        pos: ChunkPos,
        mut buffers: MeshBuffers,
        eye: Vec3,
    ) -> Self {
        let span = tracing::debug_span!("sort", chunk = ?pos.0);
        let task = TaskOutcome::spawn(span, move || {
            buffers.sort_back_to_front(eye);
            buffers
        });
        Self { seq, task }
    }

    /// Rechecks all candidates on a cell crossing and only newly installed meshes on stationary frames.
    /// In-flight replacements get their own check on installation. Movement must not invalidate them.
    pub(crate) fn start(
        mut commands: Commands<'_, '_>,
        anchor: RenderAnchor<'_, '_>,
        map: Res<'_, ChunkMap>,
        mut chunks: Query<'_, '_, SortCandidate<'_>, Without<MeshTask>>,
        installed: Query<'_, '_, Entity, With<CheckTranslucentOrder>>,
        mut last_cell: Local<'_, Option<IVec3>>,
    ) {
        let Some(eye) = anchor.eye() else {
            return;
        };
        let cell = eye.floor().as_ivec3();
        let moved = last_cell.replace(cell) != Some(cell);
        if moved {
            // Only the cube of chunks around the eye can be in range. Looking them up keeps a
            // cell crossing independent of the tens of thousands of resident chunks.
            let (center, _) = ChunkPos::from_world(cell);
            let r = Self::RESORT_RADIUS;
            for z in -r..=r {
                for y in -r..=r {
                    for x in -r..=r {
                        let pos = ChunkPos(center.0 + IVec3::new(x, y, z));
                        if let Some(&entity) = map.0.get(&pos)
                            && let Ok(chunk) = chunks.get_mut(entity)
                        {
                            Self::check(&mut commands, eye, chunk);
                        }
                    }
                }
            }
        }
        // A mesh worker can finish after the player stops. Consume each install exactly once.
        for entity in &installed {
            commands.entity(entity).remove::<CheckTranslucentOrder>();
            if !moved && let Ok(chunk) = chunks.get_mut(entity) {
                Self::check(&mut commands, eye, chunk);
            }
        }
    }

    /// Requests sortable geometry or schedules the latest needed reorder for one nearby chunk.
    fn check(
        commands: &mut Commands<'_, '_>,
        eye: Vec3,
        (entity, coord, meshes, quads, seq, running): QueryItem<
            '_,
            '_,
            SortCandidate<'_>,
        >,
    ) {
        if !SortTask::in_range(coord.0, eye) {
            return;
        }
        let Some((quads, mut workspace)) = quads else {
            // A mesh built outside the sort radius has no CPU copy to reorder.
            if meshes.translucent.is_some() {
                commands.entity(entity).insert(NeedsMesh);
            }
            return;
        };
        let local_eye = eye - coord.0.origin().as_vec3();
        if workspace.source_tick != Some(quads.last_changed()) {
            // A replacement or external edit may have changed topology even at the same mesh generation.
            *workspace = SortWorkspace {
                source_tick: Some(quads.last_changed()),
                ..default()
            };
            if running {
                commands.entity(entity).remove::<SortTask>();
            }
        } else if running {
            // Coalesce movement instead of cloning geometry or cancelling its current owner.
            workspace.pending_eye = Some(local_eye);
            return;
        }
        if quads.0.is_back_to_front(local_eye) {
            return;
        }
        // Pay for the second copy only on the first actual reorder of this geometry.
        let buffers = workspace.spare.take().unwrap_or_else(|| quads.0.clone());
        commands
            .entity(entity)
            .insert(Self::new(seq.0, coord.0, buffers, local_eye));
    }

    /// Writes finished sorts into the translucent mesh indices, unless the
    /// chunk was remeshed meanwhile.
    pub(crate) fn apply(
        mut commands: Commands<'_, '_>,
        mut sorts: Query<'_, '_, FinishingSort<'_>>,
        handles: Query<'_, '_, &Mesh3d>,
        mut meshes: ResMut<'_, Assets<Mesh>>,
    ) {
        for (
            entity,
            mut sort,
            seq,
            children,
            mut quads,
            mut workspace,
            coord,
        ) in &mut sorts
        {
            let Some(outcome) = check_ready(&mut sort.task) else {
                continue;
            };
            commands.entity(entity).remove::<SortTask>();
            let pending = workspace.pending_eye.take();
            if sort.seq != seq.0 {
                continue;
            }
            let sorted = match outcome.value {
                Ok(buffers) => buffers,
                Err(err) => {
                    tracing::warn!(
                        "translucent sort for chunk {:?} failed: {}",
                        coord.0,
                        err
                    );
                    continue;
                },
            };
            if workspace
                .source_tick
                .is_some_and(|tick| tick != quads.last_changed())
            {
                *workspace = SortWorkspace::default();
                continue;
            }
            if let Some(eye) = pending {
                if quads.0.is_back_to_front(eye) {
                    workspace.spare = Some(sorted);
                    continue;
                }
                if !sorted.is_back_to_front(eye) {
                    commands
                        .entity(entity)
                        .insert(Self::new(seq.0, coord.0, sorted, eye));
                    continue;
                }
            }
            let Some(mesh) = children
                .translucent
                .and_then(|child| handles.get(child).ok())
                .and_then(|handle| meshes.get_mut(&handle.0))
            else {
                continue;
            };
            let next = TranslucentQuads(sorted);
            next.write_indices(mesh);
            workspace.spare = Some(std::mem::replace(&mut *quads, next).0);
            workspace.source_tick = Some(quads.last_changed());
        }
    }
}
