//! Components describing a chunk entity's lifecycle.

use std::sync::Arc;

use bevy::prelude::*;
use bevy::tasks::Task;
use voxel_chunk::{Chunk, ChunkPos};

use crate::task::TaskOutcome;

/// The entity whose position streaming loads chunks around.
#[derive(Clone, Copy, Component, Debug, Default)]
pub struct StreamingAnchor;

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

/// Terrain generation in progress.
#[derive(Component, Debug)]
pub struct GenTask(pub Task<TaskOutcome<Chunk>>);

/// The chunk's mesh is out of date.
#[derive(Clone, Copy, Component, Debug, Default)]
pub struct NeedsMesh;

/// The chunk was edited; its data survives unloading.
#[derive(Clone, Copy, Component, Debug, Default)]
pub struct Edited;

/// How often a failed task of this chunk was retried.
#[derive(Clone, Copy, Component, Debug, Default)]
pub struct Retries(pub u8);
