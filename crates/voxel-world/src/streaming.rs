//! Shared streaming context for systems that plan, dispatch and unload.

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;

use crate::{
    ChunkMap, ChunkPlanner, EditedChunks, StreamingConfig, StreamingStats,
    WorldSave,
};

/// The streaming resources most systems need together.
#[derive(SystemParam)]
pub(crate) struct Streaming<'w> {
    pub(crate) config: Res<'w, StreamingConfig>,
    pub(crate) planner: ResMut<'w, ChunkPlanner>,
    pub(crate) map: ResMut<'w, ChunkMap>,
    pub(crate) edited: ResMut<'w, EditedChunks>,
    pub(crate) stats: ResMut<'w, StreamingStats>,
    /// The played world's chunk store, absent when nothing is saved.
    pub(crate) save: Option<Res<'w, WorldSave>>,
}
