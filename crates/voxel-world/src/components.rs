//! Components describing a chunk entity's lifecycle.

use std::sync::Arc;

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use bevy::tasks::Task;
use voxel_chunk::{Chunk, ChunkPos, LocalPos};

use crate::task::TaskOutcome;

/// The entity whose position streaming loads chunks around.
#[derive(Clone, Copy, Component, Debug, Default)]
pub struct StreamingAnchor;

/// Where the [`StreamingAnchor`] is, for systems that stream or sort
/// around it.
#[derive(SystemParam)]
pub(crate) struct AnchorEye<'w, 's> {
    anchors: Query<'w, 's, &'static GlobalTransform, With<StreamingAnchor>>,
}

impl AnchorEye<'_, '_> {
    /// World position of the anchor, if one exists.
    pub(crate) fn eye(&self) -> Option<Vec3> {
        self.anchors.iter().next().map(GlobalTransform::translation)
    }

    /// Chunk containing the anchor, if one exists.
    pub(crate) fn chunk(&self) -> Option<ChunkPos> {
        self.eye()
            .map(|eye| ChunkPos::from_world(eye.floor().as_ivec3()).0)
    }
}

/// Marks a chunk entity; it sits at the chunk origin.
#[derive(Clone, Copy, Component, Debug, Default)]
#[require(Transform, Visibility)]
pub struct ChunkEntity;

/// Position of a chunk entity.
#[derive(Clone, Copy, Component, Debug)]
pub struct ChunkCoord(pub ChunkPos);

/// Generated (or edited) blocks of a chunk; shared with worker tasks.
#[derive(Clone, Component, Debug)]
pub struct ChunkData(pub Arc<Chunk>);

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
