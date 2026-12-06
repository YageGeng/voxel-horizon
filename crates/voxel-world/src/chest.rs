//! Session-owned inventories for placed chests, independent of chunk entity lifetimes.

use bevy::platform::collections::{HashMap, hash_map::Entry};
use bevy::prelude::*;
use voxel_inventory::Container;

use crate::{DroppedItem, drops::DropIndex};

/// Slots owned by each standard single chest.
pub const CHEST_SLOTS: usize = 27;

/// Identity of one chest installation. Reusing its cell never revives an old menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChestId {
    cell: IVec3,
    generation: u64,
}

impl ChestId {
    /// Returns the position at which this instance can be accessed.
    #[must_use]
    pub const fn cell(self) -> IVec3 {
        self.cell
    }
}

/// A sparse session map. Untouched chests have no slots allocated.
#[derive(Resource, Default)]
pub struct Chests {
    entries: HashMap<IVec3, (u64, Container<CHEST_SLOTS>)>,
    generation: u64,
}

impl Chests {
    /// Looks up the inventory only while the exact installation is still present.
    #[must_use]
    pub fn get(&self, id: ChestId) -> Option<&Container<CHEST_SLOTS>> {
        let (current, slots) = self.entries.get(&id.cell)?;
        (*current == id.generation).then_some(slots)
    }

    /// Mutably borrows a validated instance for one inventory operation.
    pub fn get_mut(
        &mut self,
        id: ChestId,
    ) -> Option<&mut Container<CHEST_SLOTS>> {
        let (current, slots) = self.entries.get_mut(&id.cell)?;
        (*current == id.generation).then_some(slots)
    }

    /// Reuses an opened instance or allocates the first inventory at this cell.
    pub(crate) fn open(&mut self, cell: IVec3) -> Option<ChestId> {
        let generation = match self.entries.entry(cell) {
            Entry::Occupied(entry) => entry.get().0,
            Entry::Vacant(entry) => {
                let Some(next) = self.generation.checked_add(1) else {
                    tracing::error!(
                        "chest instance IDs exhausted while opening {}",
                        cell
                    );
                    return None;
                };
                self.generation = next;
                entry.insert((next, Container::default()));
                next
            }
        };
        Some(ChestId { cell, generation })
    }

    /// Borrows recorded contents during the prospective world edit.
    pub(crate) fn at(&self, cell: IVec3) -> Option<&Container<CHEST_SLOTS>> {
        self.entries.get(&cell).map(|(_, slots)| slots)
    }

    /// Invalidates the installation and moves its stacks into entities at the validated position.
    pub(crate) fn spill(
        &mut self,
        cell: IVec3,
        center: Vec3,
        index: &mut DropIndex,
        commands: &mut Commands<'_, '_>,
    ) {
        let Some((_, slots)) = self.entries.remove(&cell) else {
            return;
        };
        for stack in (0..CHEST_SLOTS).filter_map(|slot| slots.stack(slot)) {
            let item = DroppedItem::new(stack, center, Vec3::Y * 2.)
                .expect("stored stacks and validated drop positions are valid");
            index.spill(item, commands);
        }
    }

    /// Every chest inventory with its cell, for saving.
    pub(crate) fn iter(
        &self,
    ) -> impl Iterator<Item = (IVec3, &Container<CHEST_SLOTS>)> {
        self.entries.iter().map(|(cell, (_, slots))| (*cell, slots))
    }

    /// Installs a saved inventory at `cell` under a fresh identity.
    pub(crate) fn restore(
        &mut self,
        cell: IVec3,
        slots: Container<CHEST_SLOTS>,
    ) {
        let Some(next) = self.generation.checked_add(1) else {
            tracing::error!(
                "chest instance IDs exhausted while restoring {}",
                cell
            );
            return;
        };
        self.generation = next;
        self.entries.insert(cell, (next, slots));
    }

    /// Releases all session inventories without recycling any previously issued identities.
    pub(crate) fn clear(mut storage: ResMut<'_, Self>) {
        storage.entries = HashMap::default();
    }
}
