//! World-wide chunk bookkeeping resources.

use std::collections::HashMap;
use std::sync::Arc;

use bevy::prelude::*;
use voxel_chunk::{Chunk, ChunkPos};
use voxel_worldgen::TerrainGenerator;

/// Entity of every chunk that exists (loading or loaded).
#[derive(Clone, Debug, Default, Resource)]
pub struct ChunkMap(pub HashMap<ChunkPos, Entity>);

/// Data of edited chunks that are currently unloaded.
#[derive(Clone, Debug, Default, Resource)]
pub struct EditedChunks(pub HashMap<ChunkPos, Arc<Chunk>>);

/// The world's terrain generator.
#[derive(Clone, Resource)]
pub struct Generator(pub Arc<TerrainGenerator>);

/// Stand-in neighbour for chunks below the world: a fully occluding
/// uniform chunk, so the underside of the world is never meshed.
#[derive(Clone, Debug, Resource)]
pub struct WorldFloor(pub Arc<Chunk>);
