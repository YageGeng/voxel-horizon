//! Model selection and the corresponding edits, independent of movement collision.

use bevy::prelude::IVec3;
use voxel_block::{Aabb, BlockId, BlockState};
use voxel_chunk::{CellEdit, ChunkPos};

use super::{BlockChange, EditError, ReadVoxels, VoxelWorld, WorldView};

/// The layer that owns a selectable model. A cover never replaces its host.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PickTarget {
    /// The primary state owns the model and is removed by mining.
    Block(BlockId),
    /// Mining removes only the visible state and leaves the original fluid in place.
    Overlay { host: BlockId, state: BlockId },
}

impl PickTarget {
    /// The model's identity for tools, drops and the existing mining protocol.
    #[must_use]
    pub const fn state(self) -> BlockId {
        match self {
            Self::Block(id) | Self::Overlay { state: id, .. } => id,
        }
    }
}

/// Borrow the geometry alongside its owner so a ray and a reach check need only one lookup.
#[derive(Clone, Copy)]
pub struct Selection<'a> {
    /// Identity to revalidate before committing a harvest.
    pub target: PickTarget,
    /// Registry entry for the visible state, which can differ from the cell's host.
    pub model: &'a BlockState,
    /// Local selection boxes after resolving the specimen and its rotation.
    pub bounds: &'a [Aabb],
}

impl WorldView<'_, '_> {
    /// Resolve the visible layer and the coordinate-specific bounds used by the crosshair.
    #[must_use]
    #[inline]
    pub fn selection(&self, cell: IVec3) -> Option<Selection<'_>> {
        let (pos, local) = ChunkPos::from_world(cell);
        let chunk = &self.chunk(pos)?.0;
        let host = chunk.get(local);
        let base = self.registry.state(host);
        let (target, model) = match self
            .registry
            .visible_overlay(base, || chunk.visuals()?.at(local))
        {
            Some((state, model)) => {
                (PickTarget::Overlay { host, state }, model)
            },
            None => (PickTarget::Block(host), base),
        };
        if model.selection.is_empty() {
            return None;
        }
        let bounds = self.registry.selection_at(model, cell, || {
            self.state(cell - IVec3::Y).is_some_and(|s| s.snow_cover)
        });
        Some(Selection {
            target,
            model,
            bounds,
        })
    }

    /// Return just the state for callers that do not need the hit geometry.
    #[must_use]
    pub fn target_state(&self, cell: IVec3) -> Option<BlockId> {
        self.selection(cell).map(|pick| pick.target.state())
    }
}

impl VoxelWorld<'_, '_> {
    /// Mine an expected state, returning its pre-break harvest form only after a successful edit.
    ///
    /// # Errors
    /// The world is remote or the underlying edit cannot commit.
    pub fn mine_block(
        &mut self,
        cell: IVec3,
        expected: BlockId,
    ) -> Result<Option<BlockId>, EditError> {
        self.mine_block_if(cell, |pick| pick.target.state() == expected)
    }

    /// Revalidate against the current model before committing. Only support loss
    /// generates automatic drops; a direct harvest belongs to the caller.
    ///
    /// # Errors
    /// The world is remote or the underlying edit cannot commit.
    pub fn mine_block_if(
        &mut self,
        cell: IVec3,
        accepts: impl FnOnce(Selection<'_>) -> bool,
    ) -> Result<Option<BlockId>, EditError> {
        if self.remote.is_some() {
            return Err(EditError::RemoteWorld);
        }
        let view = self.view();
        let Some(pick) = view.selection(cell) else {
            return Ok(None);
        };
        if !accepts(pick) {
            return Ok(None);
        }
        let harvested = view.harvest_state(cell, pick.target.state());
        match pick.target {
            PickTarget::Block(_) => {
                self.set_block(cell, BlockId::AIR)?;
            },
            PickTarget::Overlay { host, .. } => {
                let change = BlockChange::builder()
                    .before(host)
                    .edit(CellEdit::RemoveOverlay)
                    .build();
                self.apply_changes(
                    [(cell, change)].into_iter().collect(),
                    Some(cell),
                )?;
            },
        }
        Ok(Some(harvested))
    }
}
