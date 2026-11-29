//! Reading and editing blocks of loaded chunks.

use std::sync::Arc;

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use voxel_assets::Blocks;
use voxel_block::{Aabb, BlockId, BlockRegistry, BlockState};
use voxel_chunk::ChunkPos;
use voxel_physics::SolidQuery;

use crate::{ChunkData, ChunkMap, Edited, NeedsMesh};

/// Why a block could not be edited.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum EditError {
    /// The chunk holding the cell has no data yet.
    #[error("chunk of cell {0} is not loaded")]
    NotLoaded(IVec3),
    /// The cell lies above or below the world.
    #[error("cell {0} is outside the world")]
    OutOfWorld(IVec3),
}

/// Read-only view of loaded blocks, usable as a physics world.
pub struct WorldView<'a, 's> {
    map: &'a ChunkMap,
    chunks: Query<'a, 's, &'static ChunkData>,
    registry: &'a BlockRegistry,
}

impl WorldView<'_, '_> {
    /// Boxes reported for cells whose chunk is not loaded.
    const UNLOADED: &[Aabb] = &[Aabb::FULL];

    /// State at `cell`: `None` when its chunk is not loaded, air outside
    /// the world.
    #[must_use]
    pub fn block(&self, cell: IVec3) -> Option<BlockId> {
        let (pos, local) = ChunkPos::from_world(cell);
        if !pos.in_world() {
            return Some(BlockId::AIR);
        }
        let entity = self.map.0.get(&pos)?;
        Some(self.chunks.get(*entity).ok()?.0.get(local))
    }

    /// Baked state at `cell`, `None` when unloaded.
    fn state(&self, cell: IVec3) -> Option<&BlockState> {
        self.block(cell).map(|id| self.registry.state(id))
    }
}

impl SolidQuery for WorldView<'_, '_> {
    /// Unloaded cells are solid so nothing falls into missing terrain.
    fn collision_boxes(&self, cell: IVec3) -> &[Aabb] {
        self.state(cell)
            .map_or(WorldView::UNLOADED, |s| s.collision.as_slice())
    }

    fn selection_boxes(&self, cell: IVec3) -> &[Aabb] {
        self.state(cell).map_or(&[], |s| s.selection.as_slice())
    }
}

/// Block reads shared by [`VoxelReader`] and [`VoxelWorld`], derived from
/// their [`WorldView`].
pub trait ReadVoxels<'s> {
    /// A physics view of the loaded world.
    fn view(&self) -> WorldView<'_, 's>;

    /// State at `cell`; see [`WorldView::block`].
    fn block(&self, cell: IVec3) -> Option<BlockId> {
        self.view().block(cell)
    }

    /// The block registry.
    fn registry(&self) -> &BlockRegistry {
        self.view().registry
    }
}

/// Read-only world access that does not block parallel systems.
#[derive(SystemParam)]
pub struct VoxelReader<'w, 's> {
    map: Res<'w, ChunkMap>,
    chunks: Query<'w, 's, &'static ChunkData>,
    blocks: Res<'w, Blocks>,
}

impl<'s> ReadVoxels<'s> for VoxelReader<'_, 's> {
    fn view(&self) -> WorldView<'_, 's> {
        WorldView {
            map: &self.map,
            chunks: self.chunks.as_readonly(),
            registry: &self.blocks.0,
        }
    }
}

/// Block editing; marks touched chunks and neighbours for remeshing.
#[derive(SystemParam)]
pub struct VoxelWorld<'w, 's> {
    map: Res<'w, ChunkMap>,
    chunks: Query<'w, 's, &'static mut ChunkData>,
    commands: Commands<'w, 's>,
    blocks: Res<'w, Blocks>,
}

impl<'s> ReadVoxels<'s> for VoxelWorld<'_, 's> {
    fn view(&self) -> WorldView<'_, 's> {
        WorldView {
            map: &self.map,
            chunks: self.chunks.as_readonly(),
            registry: &self.blocks.0,
        }
    }
}

impl VoxelWorld<'_, '_> {
    /// Writes `id` at `cell` and returns the previous state.
    ///
    /// Writing the state already there is a no-op. Otherwise the chunk is
    /// copied only if a worker still holds its snapshot (`Arc::make_mut`). Cells on a chunk face, edge or corner also
    /// remesh the chunks sharing it, so no seams open.
    ///
    /// # Errors
    /// [`EditError::OutOfWorld`] or [`EditError::NotLoaded`].
    pub fn set_block(
        &mut self,
        cell: IVec3,
        id: BlockId,
    ) -> Result<BlockId, EditError> {
        let (pos, local) = ChunkPos::from_world(cell);
        if !pos.in_world() {
            return Err(EditError::OutOfWorld(cell));
        }
        let entity = *self.map.0.get(&pos).ok_or(EditError::NotLoaded(cell))?;
        let mut data = self
            .chunks
            .get_mut(entity)
            .map_err(|_e| EditError::NotLoaded(cell))?;
        // Compare through `Deref` first: a no-op must neither copy a shared
        // snapshot nor mark the chunk changed.
        let old = data.0.get(local);
        if old == id {
            return Ok(old);
        }
        Arc::make_mut(&mut data.0).set(local, id);
        self.commands.entity(entity).insert((NeedsMesh, Edited));
        for offset in local.border_offsets() {
            if let Some(&n) = self.map.0.get(&ChunkPos(pos.0 + offset)) {
                self.commands.entity(n).insert(NeedsMesh);
            }
        }
        tracing::debug!("block {}: {:?} -> {:?}", cell, old, id);
        Ok(old)
    }
}
