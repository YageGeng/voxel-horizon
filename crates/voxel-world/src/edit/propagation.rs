//! Stages neighbor-dependent block states against a read-only chunk snapshot: fence
//! connections, and blocks that break once the block below stops holding them.

use bevy::platform::collections::{HashMap, hash_map::Entry};
use bevy::prelude::IVec3;
use voxel_block::{BlockId, Face};

use super::{EditError, WorldView};

/// Preserves the original state even if several waves revisit a cell.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct BlockChange {
    pub(super) before: BlockId,
    pub(super) after: BlockId,
}

pub(super) type BlockChanges = HashMap<IVec3, BlockChange>;

/// Resolves connections in the affected horizontal neighborhood before any chunk is written.
pub(super) struct ConnectionUpdate<'w, 's> {
    view: WorldView<'w, 's>,
    changes: BlockChanges,
    pending: Vec<IVec3>,
}

impl<'w, 's> From<WorldView<'w, 's>> for ConnectionUpdate<'w, 's> {
    /// Starts a transaction whose reads fall through to loaded chunk data.
    fn from(view: WorldView<'w, 's>) -> Self {
        Self {
            view,
            changes: BlockChanges::default(),
            pending: Vec::new(),
        }
    }
}

impl ConnectionUpdate<'_, '_> {
    /// Reads the latest staged state, preserving unknown neighbors at unloaded boundaries.
    fn block(&self, cell: IVec3) -> Option<BlockId> {
        self.changes
            .get(&cell)
            .map(|change| change.after)
            .or_else(|| self.view.block(cell))
    }

    /// Derives this state from representable, loaded neighbors and retains unknown sides.
    fn connected_state(&self, cell: IVec3, id: BlockId) -> BlockId {
        self.view.registry.connected_state(id, |side| {
            cell.checked_add(side.normal())
                .and_then(|at| self.block(at))
        })
    }

    /// Whether `id` at `cell` hangs on a neighbor whose face toward it is not sturdy enough.
    /// An unloaded holder keeps the block, like an unloaded side keeps a connection.
    pub(super) fn unsupported(&self, cell: IVec3, id: BlockId) -> bool {
        let registry = self.view.registry;
        registry.support(id).is_some_and(|(side, support)| {
            cell.checked_add(side.normal())
                .and_then(|holder| self.block(holder))
                .is_some_and(|holder| {
                    !registry
                        .state(holder)
                        .is_face_sturdy(side.opposite(), support)
                })
        })
    }

    /// Queues the cells that depend on `cell`'s type: its horizontal sides for connections
    /// and wall-hung blocks, and the cell above for blocks standing on it.
    fn notify(&mut self, cell: IVec3) {
        self.pending.extend(
            Face::HORIZONTAL
                .into_iter()
                .chain([Face::Up])
                .filter_map(|side| cell.checked_add(side.normal())),
        );
    }

    /// Stages an explicit replacement and notifies all sides of its new type or orientation.
    pub(super) fn replace(
        &mut self,
        cell: IVec3,
        before: BlockId,
        requested: BlockId,
    ) {
        let after = self.connected_state(cell, requested);
        if before != after {
            self.changes.insert(cell, BlockChange { before, after });
            self.notify(cell);
        }
    }

    /// Recomputes one cell and reports whether it changed a previously staged entry.
    fn refresh(&mut self, cell: IVec3) -> bool {
        let Some(before) = self.block(cell) else {
            return false;
        };
        let registry = self.view.registry;
        // A block that lost its support breaks; any other block only reconnects.
        let after = if self.unsupported(cell, before) {
            BlockId::AIR
        } else {
            self.connected_state(cell, before)
        };
        if before == after {
            return false;
        }
        let old = registry.state(before);
        let new = registry.state(after);
        if after == BlockId::AIR {
            self.notify(cell);
        } else if new.solid {
            // Connection bits cannot change the block's type, tags or gate orientation.
            for side in Face::HORIZONTAL {
                if old.occludes.get(side.index())
                    != new.occludes.get(side.index())
                    && let Some(at) = cell.checked_add(side.normal())
                {
                    self.pending.push(at);
                }
            }
        }
        match self.changes.entry(cell) {
            Entry::Occupied(mut previous) => {
                previous.get_mut().after = after;
                true
            },
            Entry::Vacant(slot) => {
                slot.insert(BlockChange { before, after });
                false
            },
        }
    }

    /// Returns the net changes after all affected cells reach a stable state.
    pub(super) fn settle(
        mut self,
        loaded: &[IVec3],
    ) -> Result<BlockChanges, EditError> {
        let mut revisited = false;
        for &cell in loaded {
            revisited |= self.refresh(cell);
        }
        let mut wave = Vec::new();
        let mut checkpoint = None;
        let mut feedback_waves = 0usize;
        while let Some(&affected) = self.pending.first() {
            self.pending.sort_unstable_by_key(|cell| cell.to_array());
            self.pending.dedup();
            // A repeated frontier with the same staged states repeats forever. Keep one
            // checkpoint at power-of-two intervals (Brent), only after a cell changes twice.
            if revisited {
                feedback_waves += 1;
                if checkpoint.as_ref().is_some_and(|(frontier, changes)| {
                    frontier == &self.pending && changes == &self.changes
                }) {
                    return Err(EditError::UnstableConnections(affected));
                }
                if feedback_waves.is_power_of_two() {
                    checkpoint =
                        Some((self.pending.clone(), self.changes.clone()));
                }
            }
            std::mem::swap(&mut wave, &mut self.pending);
            for cell in wave.drain(..) {
                revisited |= self.refresh(cell);
            }
        }
        if revisited {
            self.changes
                .retain(|_, change| change.before != change.after);
        }
        Ok(self.changes)
    }
}
