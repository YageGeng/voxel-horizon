//! Reading and editing blocks of loaded chunks.

mod occupancy;
mod placement;
mod propagation;
mod selection;
pub use placement::Placement;
pub use selection::{PickTarget, Selection};

use std::{collections::BTreeMap, sync::Arc};

use bevy::ecs::entity::EntityHashSet;
use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use voxel_assets::{Blocks, Items};
use voxel_block::{
    Aabb, BlockId, BlockRegistry, BlockState, Face, FluidLevel, ViewMedium,
};
use voxel_chunk::{ChunkPos, LocalPos};
use voxel_physics::SolidQuery;

use crate::{
    BlockShapesChanged, ChunkData, ChunkEdited, ChunkMap, ChunkRevision,
    DroppedItem, Edited, NeedsMesh, Unsaved,
};
use propagation::{BlockChange, BlockChanges, ConnectionUpdate};

/// Why a block could not be edited.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum EditError {
    /// Remote terrain is only changed by replicated server revisions.
    #[error("the server owns this terrain")]
    RemoteWorld,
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
    /// An attachment needs a valid floor, wall or ceiling.
    #[error("no suitable support at {0}")]
    Unsupported(IVec3),
    /// Only an unoccupied water cell may receive an aquatic attachment.
    #[error("cannot plant an underwater cover at {0}")]
    InvalidOverlay(IVec3),
}

pub use voxel_physics::WaterContact as FluidContact;

/// Read-only view of loaded blocks, usable as a physics world.
pub struct WorldView<'a, 's> {
    map: &'a ChunkMap,
    chunks: Query<'a, 's, &'static ChunkData>,
    registry: &'a BlockRegistry,
}

impl WorldView<'_, '_> {
    /// Cells above the eye [`Self::fluid_surface`] reads at most.
    const SURFACE_SEARCH: u32 = 16;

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

    /// Resolve the pre-break appearance before an edit can remove the snow under
    /// a plant. The caller supplies the actual detached state, including a cover.
    #[must_use]
    pub fn harvest_state(&self, cell: IVec3, state: BlockId) -> BlockId {
        self.registry.harvest_state(state, || {
            self.state(cell - IVec3::Y)
                .is_some_and(|support| support.snow_cover)
        })
    }

    /// Read the optional underwater plant separately from its host fluid.
    #[must_use]
    pub fn overlay(&self, cell: IVec3) -> Option<BlockId> {
        let (pos, local) = ChunkPos::from_world(cell);
        self.chunk(pos)?.0.visuals()?.at(local)
    }

    /// Returns only mapped chunks with currently installed terrain data.
    pub(crate) fn chunk(&self, pos: ChunkPos) -> Option<&ChunkData> {
        self.chunks.get(*self.map.0.get(&pos)?).ok()
    }

    /// Samples the optical medium at a point, including the gap above exposed water.
    pub fn view_medium(&self, point: Vec3) -> ViewMedium {
        let origin = point.floor();
        let cell = origin.as_ivec3();
        let Some(id) = self.block(cell) else {
            return ViewMedium::Air;
        };
        let block = self.registry.block_of(id);
        let fluid = self.registry.state(id).fluid;
        // The mesher fills the whole cell when its top is covered. Only a point
        // within the possible air gap needs a second voxel lookup.
        if block.view_medium != ViewMedium::Air
            && point.y - origin.y
                >= fluid.map_or(block.exposed_height, FluidLevel::height)
        {
            let above = self.block(cell + IVec3::Y).unwrap_or(BlockId::AIR);
            // A fluid fills its cell only under the same fluid, like vanilla fluid height.
            let open = if fluid.is_some() {
                !self.registry.same_block(id, above)
            } else {
                above == BlockId::AIR
            };
            if open {
                return ViewMedium::Air;
            }
        }
        block.view_medium
    }

    /// Height of the surface of the fluid column the cell at `eye` lies in: the top of its
    /// topmost cell of the same fluid, at that cell's fluid height, searching at most
    /// 16 cells above the starting cell. `None` when the cell holds no fluid; a column
    /// taller than the search counts its last cell searched as the top.
    pub fn fluid_surface(&self, eye: Vec3) -> Option<f32> {
        let mut cell = eye.floor().as_ivec3();
        let mut id = self.block(cell)?;
        for _ in 0..=Self::SURFACE_SEARCH {
            let above = self.block(cell + IVec3::Y).unwrap_or(BlockId::AIR);
            let height = self.registry.fluid_height(id, above)?;
            // Vanilla fills a cell under more of its fluid; any other cell holds the top.
            if height < 1. {
                return Some(cell.y as f32 + height);
            }
            cell += IVec3::Y;
            id = above;
        }
        Some(cell.y as f32)
    }

    /// Fluid cells overlapping `body` whose surface reaches its bottom, vanilla-style: the
    /// deepest sets the depth, and their flows average, each scaled by the depth found so
    /// far while it is below 0.4. Unloaded cells count as dry.
    #[must_use]
    pub fn fluid_contact(&self, body: Aabb) -> FluidContact {
        // Vanilla shrinks the box slightly so touching faces do not count.
        let inset = Vec3::splat(0.001);
        let (min, max) = (body.min + inset, body.max - inset);
        let (lo, hi) = (min.floor().as_ivec3(), max.ceil().as_ivec3());
        let read = |cell| self.block(cell).unwrap_or(BlockId::AIR);
        let mut contact = FluidContact::default();
        let mut cells = 0u16;
        for x in lo.x..hi.x {
            for y in lo.y..hi.y {
                for z in lo.z..hi.z {
                    let cell = IVec3::new(x, y, z);
                    let Some(height) = self
                        .registry
                        .fluid_height(read(cell), read(cell + IVec3::Y))
                    else {
                        continue;
                    };
                    let surface = y as f32 + height;
                    if surface < min.y {
                        continue;
                    }
                    contact.wet = true;
                    contact.depth = contact.depth.max(surface - min.y);
                    let flow =
                        self.registry.fluid_flow(|offset| read(cell + offset));
                    // Vanilla weakens the push in water shallower than 0.4.
                    contact.flow += if contact.depth < 0.4 {
                        flow * contact.depth
                    } else {
                        flow
                    };
                    cells += 1;
                }
            }
        }
        if cells > 0 {
            contact.flow /= f32::from(cells);
        }
        contact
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

    /// Share the resolved model bounds with server reach checks and client outlines.
    fn selection_boxes(&self, cell: IVec3) -> &[Aabb] {
        self.selection(cell).map_or(&[], |pick| pick.bounds)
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
#[derive(SystemParam, typed_builder::TypedBuilder)]
pub struct VoxelWorld<'w, 's> {
    #[builder(default)]
    remote: Option<Res<'w, crate::RemoteWorld>>,
    #[builder(default)]
    chests: Option<ResMut<'w, crate::Chests>>,
    #[builder(default)]
    pub(crate) furnaces: Option<ResMut<'w, crate::Furnaces>>,
    /// Scheduled fluid ticks, woken by every change beside a fluid.
    #[builder(default)]
    pub(crate) fluids: Option<ResMut<'w, crate::FluidTicks>>,
    drops: occupancy::EditDrops<'w, 's>,
    map: Res<'w, ChunkMap>,
    chunks: Query<'w, 's, &'static mut ChunkData>,
    revisions: Query<'w, 's, &'static mut ChunkRevision>,
    // Standalone ECS worlds may use this editor before installing the simulation plugin.
    #[builder(default)]
    edited: Option<ResMut<'w, Messages<ChunkEdited>>>,
    commands: Commands<'w, 's>,
    pub(crate) blocks: Res<'w, Blocks>,
    /// Drop table for blocks that break when their support goes away.
    #[builder(default)]
    items: Option<Res<'w, Items>>,
}

/// Safe drop positions for the storage blocks removed by an edit.
struct StorageSpills {
    chests: Vec<(IVec3, Vec3)>,
    furnaces: Vec<(IVec3, Vec3)>,
}

/// Committed cell edits grouped in chunk coordinate order for publication.
type WrittenChunks =
    BTreeMap<[i32; 3], (Entity, Vec<(LocalPos, voxel_chunk::CellEdit)>)>;

/// Effects of a terrain write that are published once all changed cells are readable.
#[derive(typed_builder::TypedBuilder)]
struct CommittedEdit {
    #[builder(default)]
    dirty: EntityHashSet,
    #[builder(default)]
    written: WrittenChunks,
    #[builder(default)]
    shapes: Vec<(IVec3, BlockId, BlockId)>,
    #[builder(default)]
    broken: Vec<(IVec3, BlockId)>,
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
    pub fn open_chest(&mut self, cell: IVec3) -> Option<crate::BlockEntityId> {
        if !self.registry().is_chest(self.block(cell)?) {
            return None;
        }
        self.chests.as_deref_mut()?.open(cell)
    }

    /// Opens an instance only for a currently loaded furnace.
    pub fn open_furnace(
        &mut self,
        cell: IVec3,
    ) -> Option<crate::BlockEntityId> {
        if !self.registry().is_furnace(self.block(cell)?) {
            return None;
        }
        self.furnaces.as_deref_mut()?.open(cell)
    }

    /// Borrows the exact chest addressed by a validated menu.
    pub fn chest(
        &self,
        id: crate::BlockEntityId,
    ) -> Option<&voxel_inventory::Container<{ crate::CHEST_SLOTS }>> {
        self.chests.as_deref()?.get(id)
    }

    /// Borrows the exact furnace addressed by a validated menu.
    pub fn furnace(
        &self,
        id: crate::BlockEntityId,
    ) -> Option<&voxel_inventory::Furnace> {
        self.furnaces.as_deref()?.get(id)
    }

    /// Borrows the exact chest addressed by a validated menu.
    pub fn chest_mut(
        &mut self,
        id: crate::BlockEntityId,
    ) -> Option<&mut voxel_inventory::Container<{ crate::CHEST_SLOTS }>> {
        self.chests.as_deref_mut()?.get_mut(id)
    }

    /// Borrows the exact furnace addressed by a validated menu.
    pub fn furnace_mut(
        &mut self,
        id: crate::BlockEntityId,
    ) -> Option<&mut voxel_inventory::Furnace> {
        self.furnaces.as_deref_mut()?.get_mut(id)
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
        // The mirror must keep its authoritative revision until a server delta arrives.
        if self.remote.is_some() {
            return Err(EditError::RemoteWorld);
        }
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
        if update.unsupported(cell, id) {
            tracing::debug!("rejected unsupported block at {}", cell);
            return Err(EditError::Unsupported(cell));
        }
        update.replace(cell, old, id);
        let changes = update.settle(&[]).inspect_err(|err| {
            tracing::warn!("rejected block edit at {}: {}", cell, err);
        })?;
        // Collision checks follow the primary shape even when a cover detaches.
        for (&at, change) in &changes {
            if !accepts(at, self.blocks.0.state(change.after())) {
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
            Ok(()) => {},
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
            },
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
        // Overlay edits do not change the primary light source or shape.
        let after = registry.emissions().level(change.after());
        let direct = if before == after {
            0
        } else {
            before.max(after)
        };
        if direct == max
            || registry
                .state(change.before)
                .same_light_shape(registry.state(change.after()))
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
        let spills = self.displace_edit_drops(&changes).inspect_err(|err| {
            tracing::debug!("block edit could not commit: {}", err)
        })?;
        let committed = self.write_changes(&changes, explicit);
        self.settle_edit_drops(spills, &committed.broken);
        self.publish_changes(committed, changes);
        Ok(())
    }

    /// Validates all drop positions before moving active drops out of the proposed geometry.
    fn displace_edit_drops(
        &mut self,
        changes: &BlockChanges,
    ) -> Result<StorageSpills, EditError> {
        let terrain = occupancy::EditedTerrain {
            view: WorldView {
                map: &self.map,
                chunks: self.chunks.as_readonly(),
                registry: &self.blocks.0,
            },
            changes,
        };
        // Any failed clearance check rejects the entire edit before it can move a stack.
        let moves = self.drops.displacements(&terrain)?;
        let spills = StorageSpills {
            chests: terrain.spills(self.chests.as_deref())?,
            furnaces: terrain.spills(self.furnaces.as_deref())?,
        };
        for (id, offset) in moves {
            self.drops.wake(id, offset, &mut self.commands);
        }
        Ok(spills)
    }

    /// Writes staged states and groups the chunks, shapes and drops affected by the edit.
    fn write_changes(
        &mut self,
        changes: &BlockChanges,
        explicit: Option<IVec3>,
    ) -> CommittedEdit {
        let mut committed = CommittedEdit::builder().build();
        let record_edits = self.edited.is_some();
        // Snapshot every dependent drop before the first write. Iteration order must
        // not decide whether a detached plant observes the old or the new support.
        let view = self.view();
        committed.broken.extend(changes.iter().filter_map(
            |(&cell, change)| {
                // Only support propagation sets detached, independently of the edit kind.
                Some((cell, view.harvest_state(cell, change.detached?)))
            },
        ));
        for (&cell, change) in changes {
            let (pos, local) = ChunkPos::from_world(cell);
            // Staging read every changed cell using this same system borrow. Chunk
            // membership and components cannot change between validation and this write.
            let (entity, edits) = committed
                .written
                .entry(pos.0.to_array())
                .or_insert_with(|| {
                    let entity =
                        *self.map.0.get(&pos).expect("staged chunk is mapped");
                    (entity, Vec::new())
                });
            let entity = *entity;
            let light_range = self.edit_light_range(pos, local, change);
            let mut data =
                self.chunks.get_mut(entity).expect("staged chunk is loaded");
            // Publish the exact operation applied here so observers never have to
            // infer an overlay removal from a repeated fluid state.
            let edit = change.edit;
            Arc::make_mut(&mut data.0).apply_edit(local, edit);
            // Every written chunk needs a revision. Only message consumers need cell details.
            if record_edits {
                edits.push((local, edit));
            }
            // Preserve both player changes and detached items in memory. Pure
            // fence links are derived and must not pin untouched terrain.
            if explicit == Some(cell) || change.detached.is_some() {
                self.commands.entity(entity).insert(Edited);
            }
            if explicit == Some(cell) {
                tracing::debug!(
                    "block {}: {:?} -> {:?}",
                    cell,
                    change.before,
                    change.edit
                );
            }
            committed.dirty.insert(entity);
            let before = self.blocks.0.state(change.before);
            let after = self.blocks.0.state(change.after());
            if !before.same_light_shape(after) {
                committed.shapes.push((cell, change.before, change.after()));
            }
            if light_range > 0 {
                committed.dirty.extend(pos.neighbors().filter_map(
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
            committed.dirty.extend(local.border_offsets().filter_map(
                |offset| self.map.0.get(&ChunkPos(pos.0 + offset)).copied(),
            ));
        }
        committed
    }

    /// Retires removed storage handles and spawns prepared drops after the write commits.
    fn settle_edit_drops(
        &mut self,
        spills: StorageSpills,
        broken: &[(IVec3, BlockId)],
    ) {
        if let Some(chests) = self.chests.as_deref_mut() {
            chests.spill(
                spills.chests,
                &mut self.drops.index,
                &mut self.commands,
            );
        }
        if let Some(furnaces) = self.furnaces.as_deref_mut() {
            furnaces.spill(
                spills.furnaces,
                &mut self.drops.index,
                &mut self.commands,
            );
        }
        if let Some(items) = self.items.as_deref() {
            for &(cell, id) in broken {
                let kind = self.blocks.0.state(id).block;
                tracing::debug!(
                    "{} at {} lost its support and broke",
                    self.blocks.0.block(kind).name,
                    cell
                );
                // Losing support must yield the same species as mining this state.
                if let Some(drop) = items
                    .0
                    .block_drop(id)
                    .and_then(|item| DroppedItem::mined(item, cell, Face::Up))
                {
                    self.drops.index.spill(drop, &mut self.commands);
                }
            }
        }
    }

    /// Marks meshes and saves dirty, publishes edit notifications and wakes nearby fluids.
    fn publish_changes(
        &mut self,
        committed: CommittedEdit,
        changes: BlockChanges,
    ) {
        for entity in committed.dirty {
            self.commands.entity(entity).insert(NeedsMesh);
        }
        // Publish once per chunk only after every cell in the transaction is readable.
        for (coords, (entity, mut edits)) in committed.written {
            self.commands.entity(entity).insert(Unsaved);
            let mut rev = self
                .revisions
                .get_mut(entity)
                .expect("chunk data requires a revision");
            rev.0 = rev.0.wrapping_add(1);
            if let Some(messages) = self.edited.as_deref_mut() {
                edits.sort_unstable_by_key(|(local, _)| local.index());
                messages.write(ChunkEdited {
                    pos: ChunkPos(IVec3::from_array(coords)),
                    rev: *rev,
                    edits,
                });
            }
        }
        if !committed.shapes.is_empty() {
            self.commands.trigger(BlockShapesChanged(committed.shapes));
        }
        if let Some(ticks) = self.fluids.as_deref_mut() {
            let view = WorldView {
                map: &self.map,
                chunks: self.chunks.as_readonly(),
                registry: &self.blocks.0,
            };
            let fluid = |at| {
                view.block(at)
                    .is_some_and(|id| view.registry.state(id).fluid.is_some())
            };
            // Cover-only operations must neither wake nor reschedule the host fluid.
            for (cell, change) in changes {
                if change.before != change.after() {
                    ticks.changed(cell, fluid);
                }
            }
        }
    }
}
