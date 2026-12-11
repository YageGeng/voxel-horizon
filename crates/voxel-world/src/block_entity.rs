//! Session-owned storage of placed blocks that hold items, like vanilla block entities:
//! chests and furnaces, independent of chunk entity lifetimes.

use bevy::platform::collections::{HashMap, hash_map::Entry};
use bevy::prelude::*;
use voxel_inventory::{Container, Furnace, ItemStack};

use crate::{DroppedItem, drops::DropIndex};

/// Slots owned by each standard single chest.
pub use voxel_inventory::CHEST_SLOTS;

/// The inventories of placed chests.
pub type Chests = BlockEntities<Container<CHEST_SLOTS>>;

/// The slots and counters of placed furnaces.
pub type Furnaces = BlockEntities<Furnace>;

/// Identity of one placed block's storage. Reusing its cell never revives an old menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BlockEntityId {
    cell: IVec3,
    generation: u64,
}

impl BlockEntityId {
    /// Returns the installation identity used by remote viewers.
    pub const fn generation(self) -> u64 {
        self.generation
    }

    /// Returns the position at which this instance can be accessed.
    #[must_use]
    pub const fn cell(self) -> IVec3 {
        self.cell
    }
}

/// A sparse session map of one kind of block storage. Blocks never opened have none.
#[derive(Resource)]
pub struct BlockEntities<T: Send + Sync + 'static> {
    entries: HashMap<IVec3, (u64, T)>,
    generation: u64,
}

impl<T: Send + Sync + 'static> Default for BlockEntities<T> {
    /// An empty map whose first instance gets identity 1.
    fn default() -> Self {
        Self {
            entries: HashMap::default(),
            generation: 0,
        }
    }
}

impl<T: AsRef<[Option<ItemStack>]> + Default + Send + Sync + 'static>
    BlockEntities<T>
{
    /// Looks up the storage only while the exact installation is still present.
    #[must_use]
    pub fn get(&self, id: BlockEntityId) -> Option<&T> {
        let (current, storage) = self.entries.get(&id.cell)?;
        (*current == id.generation).then_some(storage)
    }

    /// Mutably borrows a validated instance for one inventory operation.
    pub fn get_mut(&mut self, id: BlockEntityId) -> Option<&mut T> {
        let (current, storage) = self.entries.get_mut(&id.cell)?;
        (*current == id.generation).then_some(storage)
    }

    /// Replaces a remote baseline under the identity allocated by its authority.
    pub fn mirror(
        &mut self,
        cell: IVec3,
        generation: u64,
        value: T,
    ) -> BlockEntityId {
        self.generation = self.generation.max(generation);
        self.entries.insert(cell, (generation, value));
        BlockEntityId { cell, generation }
    }

    /// Discards a closed remote baseline only if it still names this installation.
    pub fn forget_mirror(&mut self, cell: IVec3, generation: u64) {
        if let Entry::Occupied(entry) = self.entries.entry(cell)
            && entry.get().0 == generation
        {
            entry.remove();
        }
    }

    /// Reuses an opened instance or allocates the first storage at this cell.
    pub(crate) fn open(&mut self, cell: IVec3) -> Option<BlockEntityId> {
        let generation = match self.entries.entry(cell) {
            Entry::Occupied(entry) => entry.get().0,
            Entry::Vacant(entry) => {
                let Some(next) = self.generation.checked_add(1) else {
                    tracing::error!(
                        "block storage IDs exhausted while opening {}",
                        cell
                    );
                    return None;
                };
                self.generation = next;
                entry.insert((next, T::default()));
                next
            },
        };
        Some(BlockEntityId { cell, generation })
    }

    /// Borrows recorded contents during the prospective world edit.
    pub(crate) fn at(&self, cell: IVec3) -> Option<&T> {
        self.entries.get(&cell).map(|(_, storage)| storage)
    }

    /// Invalidates each installation of `spills` and moves its stacks into entities at its
    /// validated position.
    pub(crate) fn spill(
        &mut self,
        spills: Vec<(IVec3, Vec3)>,
        index: &mut DropIndex,
        commands: &mut Commands<'_, '_>,
    ) {
        for (cell, center) in spills {
            let Some((_, storage)) = self.entries.remove(&cell) else {
                continue;
            };
            for stack in storage.as_ref().iter().flatten() {
                let item = DroppedItem::new(*stack, center, Vec3::Y * 2.)
                    .expect(
                        "stored stacks and validated drop positions are valid",
                    );
                index.spill(item, commands);
            }
        }
    }

    /// Every storage with its cell, for saving.
    pub(crate) fn iter(&self) -> impl Iterator<Item = (IVec3, &T)> {
        self.entries
            .iter()
            .map(|(cell, (_, storage))| (*cell, storage))
    }

    /// Mutably borrows the storage at `cell`, whatever its identity, for the world's own
    /// updates.
    pub(crate) fn at_mut(&mut self, cell: IVec3) -> Option<&mut T> {
        self.entries.get_mut(&cell).map(|(_, storage)| storage)
    }

    /// Installs a saved storage at `cell` under a fresh identity.
    pub(crate) fn restore(&mut self, cell: IVec3, storage: T) {
        let Some(next) = self.generation.checked_add(1) else {
            tracing::error!(
                "block storage IDs exhausted while restoring {}",
                cell
            );
            return;
        };
        self.generation = next;
        self.entries.insert(cell, (next, storage));
    }

    /// Releases all session storage without recycling any previously issued identities.
    pub(crate) fn clear(mut storage: ResMut<'_, Self>) {
        storage.entries = HashMap::default();
    }
}
