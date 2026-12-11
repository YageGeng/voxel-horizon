//! Components describing a chunk entity's lifecycle.

use std::sync::Arc;

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use bevy::tasks::Task;
use voxel_block::BlockId;
use voxel_chunk::{Chunk, ChunkPos, LocalPos};

use crate::task::TaskOutcome;

/// An entity whose position streaming loads chunks around.
#[derive(Clone, Copy, Component, Debug, Default)]
pub struct StreamingAnchor;

/// Independent anchors can stream from their root transform without transform propagation.
type AnchorTransform<'a> =
    (&'a GlobalTransform, Option<&'a Transform>, Has<ChildOf>);

/// Reads the world positions that drive terrain streaming.
#[derive(SystemParam)]
pub(crate) struct AnchorEye<'w, 's> {
    anchors: Query<'w, 's, AnchorTransform<'static>, With<StreamingAnchor>>,
}

impl AnchorEye<'_, '_> {
    /// Collects unique anchor chunks in a stable order independent of ECS iteration.
    pub(crate) fn collect_chunks(&self, anchors: &mut Vec<ChunkPos>) {
        anchors.clear();
        anchors.extend(self.anchors.iter().map(|(global, local, parented)| {
            // A parented anchor needs its propagated world position, while a root anchor
            // can also run in a MinimalPlugins app with only its local transform maintained.
            let position = match (local, parented) {
                (Some(transform), false) => transform.translation,
                _ => global.translation(),
            };
            ChunkPos::from_world(position.floor().as_ivec3()).0
        }));
        anchors.sort_unstable_by_key(|pos| pos.0.to_array());
        anchors.dedup();
    }
}

/// Marks a chunk entity; it sits at the chunk origin.
#[derive(Clone, Copy, Component, Debug, Default)]
#[require(Transform, ChunkRevision)]
pub struct ChunkEntity;

/// Position of a chunk entity.
#[derive(Clone, Copy, Component, Debug)]
pub struct ChunkCoord(pub ChunkPos);

/// Generated (or edited) blocks of a chunk; shared with worker tasks.
#[derive(Clone, Component, Debug)]
#[require(ChunkRevision)]
pub struct ChunkData(pub Arc<Chunk>);

/// Counts committed edit transactions during the lifetime of a loaded chunk.
#[derive(Clone, Copy, Component, Debug, Default, Eq, PartialEq)]
pub struct ChunkRevision(pub u64);

/// Final block states committed together to one loaded chunk.
#[derive(Clone, Debug, Message)]
pub struct ChunkEdited {
    /// Position of the modified chunk.
    pub pos: ChunkPos,
    /// Revision after the edit was committed.
    pub rev: ChunkRevision,
    /// Updated states in local storage order.
    pub edits: Vec<(LocalPos, BlockId)>,
}

/// Geometry changes that can invalidate client lighting and section visibility.
#[derive(Debug, Event)]
pub struct BlockShapesChanged(pub Vec<(IVec3, BlockId, BlockId)>);

/// Terrain generation in progress, including the cells needing initial connections.
#[derive(Component, Debug)]
pub struct GenTask(pub Task<TaskOutcome<(Chunk, Vec<LocalPos>)>>);

/// The chunk's mesh is out of date.
#[derive(Clone, Copy, Component, Debug, Default)]
pub struct NeedsMesh;

/// The chunk was edited; its data survives unloading.
#[derive(Clone, Copy, Component, Debug, Default)]
pub struct Edited;

/// How often a failed task of this chunk was retried.
#[derive(Clone, Copy, Component, Debug, Default)]
pub struct Retries(pub u8);
