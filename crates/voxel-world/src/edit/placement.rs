//! One placement resolver for local input, remote previews and authoritative edits.

use bevy::prelude::{IVec3, Vec3};
use voxel_assets::BlockItem;
use voxel_block::{BlockId, BlockState, Face, ViewMedium};
use voxel_chunk::CellEdit;
use voxel_physics::RayHit;

use super::{
    BlockChange, BlockChanges, EditError, ReadVoxels, VoxelWorld, WorldView,
};

/// A resolved candidate can only consume a stack if the original destination still matches.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Placement {
    pub cell: IVec3,
    pub state: BlockId,
    previous: BlockId,
}

impl WorldView<'_, '_> {
    /// Derive the destination and first supported pose from an actual hit. Vertical
    /// pitch is useful for attachments while furniture uses the player's yaw alone.
    #[must_use]
    pub fn placement(
        &self,
        item: BlockItem,
        hit: RayHit,
        ray: Vec3,
        horizontal: Vec3,
    ) -> Option<Placement> {
        let target = self.block(hit.cell)?;
        let replace = self.registry.placement_target(target);
        let cell = if replace {
            hit.cell
        } else {
            hit.cell.checked_add(hit.face.normal())?
        };
        let previous = self.block(cell)?;
        if !self.registry.placement_target(previous) {
            return None;
        }
        let pose = self.registry.place_from(
            item.default_state(self.registry),
            hit.face,
            horizontal,
            hit.point.y - hit.cell.y as f32,
        );
        let clicked = (!replace).then_some(hit.face);
        let state = self
            .registry
            .attachments(pose, clicked, ray)
            .into_iter()
            .find(|&id| self.placement_supported(cell, id))?;
        if state == previous {
            return None;
        }
        // This applies to *every* placement, including a solid block targeting
        // the adjacent water through an otherwise ordinary floor or wall click.
        if self.registry.block_of(previous).view_medium == ViewMedium::Water
            && !self.accepts_overlay(cell, previous, state)
        {
            return None;
        }
        Some(Placement {
            cell,
            state,
            previous,
        })
    }

    /// Unloaded holders may keep existing attachments but cannot justify a new placement.
    fn placement_supported(&self, cell: IVec3, id: BlockId) -> bool {
        self.registry.is_supported(id, |side: Face| {
            Some(
                cell.checked_add(side.normal())
                    .and_then(|p| self.block(p))
                    .unwrap_or(BlockId::AIR),
            )
        })
    }

    /// Validate both planes before writing. No unmarked block can displace water.
    fn accepts_overlay(
        &self,
        cell: IVec3,
        host: BlockId,
        plant: BlockId,
    ) -> bool {
        self.registry.accepts_waterlogged(host, plant)
            && self.overlay(cell).is_none()
    }
}

impl VoxelWorld<'_, '_> {
    /// Commit a supported placement only once, retaining the same collision checks
    /// for connected blocks and the same host water for aquatic plants.
    pub fn place_if(
        &mut self,
        placement: Placement,
        accepts: impl FnMut(IVec3, &BlockState) -> bool,
    ) -> Result<bool, EditError> {
        let Placement {
            cell,
            state,
            previous,
        } = placement;
        if self.block(cell) != Some(previous) {
            return Ok(false);
        }
        let registry = self.registry();
        // Keep the commit path closed to unmarked blocks even if the caller
        // holds a stale or altered placement candidate.
        if registry.block_of(previous).view_medium == ViewMedium::Water {
            self.plant_overlay(cell, state)?;
            return Ok(true);
        }
        self.set_block_if(cell, state, accepts)?;
        Ok(self.block(cell) != Some(previous))
    }

    /// Publish a cover-only revision through the normal edit transaction. Because
    /// the water has no new shape, no connection or fluid simulation is needed.
    pub fn plant_overlay(
        &mut self,
        cell: IVec3,
        plant: BlockId,
    ) -> Result<(), EditError> {
        if self.remote.is_some() {
            return Err(EditError::RemoteWorld);
        }
        let view = self.view();
        let host = view.block(cell).ok_or(EditError::NotLoaded(cell))?;
        if !view.accepts_overlay(cell, host, plant) {
            return Err(EditError::InvalidOverlay(cell));
        }
        if !view.placement_supported(cell, plant) {
            return Err(EditError::Unsupported(cell));
        }
        // Carry the actual overlay edit independently of support-loss bookkeeping.
        let change = BlockChange::builder()
            .before(host)
            .edit(CellEdit::SetOverlay(plant))
            .build();
        let mut changes = BlockChanges::default();
        changes.insert(cell, change);
        self.apply_changes(changes, Some(cell))
    }
}
