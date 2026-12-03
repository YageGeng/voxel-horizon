//! Reading and editing blocks of loaded chunks.

mod occupancy;
mod propagation;

use std::sync::Arc;

use bevy::ecs::entity::EntityHashSet;
use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use voxel_assets::Blocks;
use voxel_block::{
    Aabb, BlockId, BlockRegistry, BlockState, Layer, ViewMedium,
};
use voxel_chunk::{ChunkPos, LocalPos};
use voxel_physics::{Ray, RayHit, SolidQuery};

use crate::{ChunkData, ChunkMap, Edited, NeedsMesh};
use propagation::{BlockChange, BlockChanges, ConnectionUpdate};

/// Why a block could not be edited.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum EditError {
    /// The chunk holding the cell has no data yet.
    #[error("chunk of cell {0} is not loaded")]
    NotLoaded(IVec3),
    /// A proposed collision shape was rejected before any cells were changed.
    #[error("new shape at {0} is obstructed")]
    Obstructed(IVec3),
    /// Model-dependent connections repeat without reaching a stable state.
    #[error("connections near {0} have no stable update")]
    UnstableConnections(IVec3),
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
        Some(self.chunk(pos)?.0.get(local))
    }

    /// Returns only mapped chunks with currently installed terrain data.
    pub(crate) fn chunk(&self, pos: ChunkPos) -> Option<&ChunkData> {
        self.chunks.get(*self.map.0.get(&pos)?).ok()
    }

    /// Whether another visible block stands between this lens and the selected block.
    /// Translucent materials allow the view through. Cutout blocks use their selection shape.
    #[must_use]
    pub fn obscures_target(&self, origin: Vec3, target: RayHit) -> bool {
        let dir = target.point - origin;
        Ray { origin, dir }
            .cast_boxes(dir.length(), |cell| {
                self.state(cell)
                    .filter(|state| state.layer != Layer::Translucent)
                    .map_or(&[], |state| state.selection.as_slice())
            })
            .is_some_and(|front| front.cell != target.cell)
    }

    /// Samples the optical medium at a point, including the gap above exposed water.
    pub(crate) fn view_medium(&self, point: Vec3) -> ViewMedium {
        let origin = point.floor();
        let cell = origin.as_ivec3();
        let Some(id) = self.block(cell) else {
            return ViewMedium::Air;
        };
        let block = self.registry.block_of(id);
        // The mesher fills the whole cell when its top is covered. Only a point
        // within the possible air gap needs a second voxel lookup.
        if block.view_medium != ViewMedium::Air
            && point.y - origin.y >= block.exposed_height
            && self.block(cell + IVec3::Y).unwrap_or(BlockId::AIR)
                == BlockId::AIR
        {
            return ViewMedium::Air;
        }
        block.view_medium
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
    chests: Option<ResMut<'w, crate::Chests>>,
    visibility: Option<ResMut<'w, crate::visibility::SectionGraph>>,
    drops: occupancy::EditDrops<'w, 's>,
    sky: Option<ResMut<'w, crate::sky::SkyColumns>>,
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
    /// Opens an instance only for a currently loaded block declaring chest storage.
    pub fn open_chest(&mut self, cell: IVec3) -> Option<crate::ChestId> {
        if !self.registry().is_chest(self.block(cell)?) {
            return None;
        }
        self.chests.as_deref_mut()?.open(cell)
    }

    /// Writes `id` at `cell` and returns the previous state.
    ///
    /// Writing the state already there is a no-op. Otherwise the chunk is
    /// copied only if a worker still holds its snapshot (`Arc::make_mut`).
    /// Border edits also remesh the chunks that share that border.
    ///
    /// # Errors
    /// The cell is unavailable or its connections cannot settle.
    pub fn set_block(
        &mut self,
        cell: IVec3,
        id: BlockId,
    ) -> Result<BlockId, EditError> {
        self.set_block_if(cell, id, |_, _| true)
    }

    /// Applies the edit and its connection changes only if every new shape is accepted.
    ///
    /// # Errors
    /// The cell is unavailable, its connections cannot settle, or a final shape is obstructed.
    pub fn set_block_if(
        &mut self,
        cell: IVec3,
        id: BlockId,
        mut accepts: impl FnMut(IVec3, &BlockState) -> bool,
    ) -> Result<BlockId, EditError> {
        if !ChunkPos::from_world(cell).0.in_world() {
            tracing::debug!(
                "rejected block edit outside the world at {}",
                cell
            );
            return Err(EditError::OutOfWorld(cell));
        }
        let view = self.view();
        let Some(old) = view.block(cell) else {
            tracing::debug!("could not edit unloaded cell {}", cell);
            return Err(EditError::NotLoaded(cell));
        };
        if old == id {
            return Ok(old);
        }
        let mut update = ConnectionUpdate::from(view);
        update.replace(cell, old, id);
        let changes = update.settle(&[]).inspect_err(|err| {
            tracing::warn!("rejected block edit at {}: {}", cell, err);
        })?;
        for (&at, change) in &changes {
            if !accepts(at, self.blocks.0.state(change.after)) {
                tracing::debug!("block edit at {} obstructed at {}", cell, at);
                return Err(EditError::Obstructed(at));
            }
        }
        self.apply_changes(changes, Some(cell))?;
        Ok(old)
    }

    /// Reconciles the newly available connections and any changes they propagate.
    pub(crate) fn reconnect(&mut self, cells: &[IVec3]) {
        match ConnectionUpdate::from(self.view())
            .settle(cells)
            .and_then(|c| self.apply_changes(c, None))
        {
            Ok(()) => {}
            Err(err) => {
                // Independent chunks can arrive together. A malformed connection cycle
                // must not discard healthy updates elsewhere in the same load batch.
                tracing::warn!(
                    "retrying loaded connections individually after {}",
                    err
                );
                for seed in cells {
                    let update = ConnectionUpdate::from(self.view());
                    if let Ok(changes) =
                        update.settle(std::slice::from_ref(seed))
                        && let Err(err) = self.apply_changes(changes, None)
                    {
                        tracing::debug!(
                            "skipped obstructed connection update: {}",
                            err
                        );
                    }
                }
            }
        }
    }

    /// Bounds the light that can change at an edited cell, including paths opened or closed by a wall.
    fn edit_light_range(
        &self,
        pos: ChunkPos,
        local: LocalPos,
        change: &BlockChange,
    ) -> u8 {
        let registry = &self.blocks.0;
        let max = registry.max_light_emission();
        if max == 0 {
            return 0;
        }
        let before = registry.emissions().level(change.before);
        let after = registry.emissions().level(change.after);
        let direct = if before == after {
            0
        } else {
            before.max(after)
        };
        if direct == max
            || registry
                .state(change.before)
                .same_light_shape(registry.state(change.after))
        {
            return direct;
        }
        // Each step to the edited face consumes one level before light can travel onward.
        // Work in chunk-relative coordinates to avoid overflow at horizontal world limits.
        let mut range = direct;
        for (offset, candidate) in
            std::iter::once((IVec3::ZERO, pos)).chain(pos.neighbors())
        {
            let relative = local.as_ivec3() - ChunkPos(offset).origin();
            if ChunkPos::mesh_sample_distance(relative)
                >= i32::from(max - range)
            {
                continue;
            }
            if let Some(data) = self
                .map
                .0
                .get(&candidate)
                .and_then(|e| self.chunks.get(*e).ok())
            {
                range = range.max(
                    data.0
                        .light_sources(registry.emissions())
                        .level_at(relative),
                );
                if range == max {
                    break;
                }
            }
        }
        range
    }

    /// Writes validated changes and schedules each affected chunk for meshing once.
    fn apply_changes(
        &mut self,
        changes: BlockChanges,
        explicit: Option<IVec3>,
    ) -> Result<(), EditError> {
        let terrain = occupancy::EditedTerrain {
            view: WorldView {
                map: &self.map,
                chunks: self.chunks.as_readonly(),
                registry: &self.blocks.0,
            },
            changes: &changes,
        };
        let moves = self.drops.displacements(&terrain)?;
        let spills = terrain.chest_spills(self.chests.as_deref())?;
        for (id, offset) in moves {
            self.drops.wake(id, offset, &mut self.commands);
        }
        let mut dirty = EntityHashSet::default();
        for (cell, change) in changes {
            let (pos, local) = ChunkPos::from_world(cell);
            // Staging read every changed cell using this same system borrow. Chunk
            // membership and components cannot change between validation and this write.
            let entity = self
                .map
                .0
                .get(&pos)
                .copied()
                .expect("staged chunk is mapped");
            let light_range = self.edit_light_range(pos, local, &change);
            let mut data =
                self.chunks.get_mut(entity).expect("staged chunk is loaded");
            Arc::make_mut(&mut data.0).set(local, change.after);
            if explicit == Some(cell) {
                self.commands.entity(entity).insert(Edited);
                tracing::debug!(
                    "block {}: {:?} -> {:?}",
                    cell,
                    change.before,
                    change.after
                );
            }
            dirty.insert(entity);
            let before = self.blocks.0.state(change.before);
            let after = self.blocks.0.state(change.after);
            // Connectivity depends only on the edited cell's full occlusion, not on adjacent meshes or lighting.
            if before.is_full_occluder() != after.is_full_occluder()
                && let Some(graph) = self.visibility.as_deref_mut()
            {
                graph.invalidate(pos);
            }
            if let Some(sky) = self.sky.as_deref_mut()
                && !before.same_light_shape(after)
            {
                sky.edit(
                    cell,
                    &self.map,
                    &self.chunks.as_readonly(),
                    &self.blocks.0,
                    &mut dirty,
                );
            }
            if light_range > 0 {
                dirty.extend(pos.neighbors().filter_map(
                    |(offset, neighbor)| {
                        // A face can sample one cell beyond the receiving chunk's geometry.
                        let relative =
                            local.as_ivec3() - ChunkPos(offset).origin();
                        (ChunkPos::mesh_sample_distance(relative)
                            < i32::from(light_range))
                        .then(|| self.map.0.get(&neighbor).copied())
                        .flatten()
                    },
                ));
            }
            dirty.extend(local.border_offsets().filter_map(|offset| {
                self.map.0.get(&ChunkPos(pos.0 + offset)).copied()
            }));
        }
        // Retire handles and publish the prepared drops only after the terrain transaction commits.
        if !spills.is_empty()
            && let Some(chests) = self.chests.as_deref_mut()
        {
            for (cell, position) in spills {
                chests.spill(
                    cell,
                    position,
                    &mut self.drops.index,
                    &mut self.commands,
                );
            }
        }
        for entity in dirty {
            self.commands.entity(entity).insert(NeedsMesh);
        }
        Ok(())
    }
}
