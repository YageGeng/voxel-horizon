//! The world's description in `level.json`, and item stacks saved by name.

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use typed_builder::TypedBuilder;
use voxel_assets::ItemRegistry;
use voxel_inventory::{Container, ItemStack};

use super::SaveError;

/// Name, seed and play times of a saved world.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TypedBuilder)]
pub struct Level {
    /// Format version; worlds written by a newer game are refused.
    #[builder(default = Level::VERSION)]
    pub version: u32,
    /// Name shown in the world list.
    pub name: String,
    /// Terrain seed.
    pub seed: i32,
    /// When the world was created, in seconds since the Unix epoch.
    #[builder(default = Level::now())]
    pub created: u64,
    /// When the world was last saved, in seconds since the Unix epoch.
    #[builder(default = Level::now())]
    pub last_played: u64,
}

impl Level {
    /// Version of the save format this game writes.
    pub const VERSION: u32 = 1;
    /// File name inside the world's folder.
    pub(crate) const FILE: &str = "level.json";

    /// The current time in seconds since the Unix epoch.
    #[must_use]
    pub fn now() -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.as_secs())
    }

    /// Reads the description of the world in folder `dir`.
    ///
    /// # Errors
    /// [`SaveError`] when the file is missing, malformed or from a newer game.
    pub fn read(dir: &Path) -> Result<Self, SaveError> {
        let level: Self =
            serde_json::from_slice(&std::fs::read(dir.join(Self::FILE))?)?;
        if level.version > Self::VERSION {
            return Err(SaveError::Corrupt(format!(
                "world format {} is newer than this game's {}",
                level.version,
                Self::VERSION
            )));
        }
        Ok(level)
    }
}

/// A stack as saved: its item's name, so that a changed content pack still reads it.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct SavedStack {
    /// Item id, such as `horizon:stone_pickaxe`.
    pub item: String,
    /// Number of items.
    pub count: u8,
}

/// One occupied slot of a saved container.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct SavedSlot {
    /// Slot index.
    pub slot: usize,
    /// What the slot holds.
    #[serde(flatten)]
    pub stack: SavedStack,
}

/// Converts stacks between items of the loaded content pack and their saved names.
pub struct ItemNames<'a>(pub &'a ItemRegistry);

impl ItemNames<'_> {
    /// The saved form of `stack`, `None` for an item this pack did not issue.
    #[must_use]
    pub fn save(&self, stack: ItemStack) -> Option<SavedStack> {
        let def = self.0.get(stack.item)?;
        Some(SavedStack {
            item: def.name.to_string(),
            count: stack.count,
        })
    }

    /// The stack `saved` names, `None` with a warning when the pack no longer has the item.
    /// Counts above the item's current slot limit are cut to it.
    #[must_use]
    pub fn load(&self, saved: &SavedStack) -> Option<ItemStack> {
        let item = saved
            .item
            .parse()
            .ok()
            .and_then(|name| self.0.by_name(&name));
        let Some(item) = item else {
            tracing::warn!(
                "dropping {} saved {} that this content pack lacks",
                saved.count,
                saved.item
            );
            return None;
        };
        let stack = ItemStack {
            item,
            count: saved.count.min(item.max_stack_size()),
        };
        stack.is_valid().then_some(stack)
    }

    /// Every occupied slot of `container` in its saved form.
    #[must_use]
    pub fn save_slots<const N: usize>(
        &self,
        container: &Container<N>,
    ) -> Vec<SavedSlot> {
        (0..N)
            .filter_map(|slot| {
                let stack = self.save(container.stack(slot)?)?;
                Some(SavedSlot { slot, stack })
            })
            .collect()
    }

    /// A container holding the saved slots that still name known items.
    #[must_use]
    pub fn load_slots<const N: usize>(
        &self,
        slots: &[SavedSlot],
    ) -> Container<N> {
        slots
            .iter()
            .filter_map(|saved| Some((saved.slot, self.load(&saved.stack)?)))
            .collect()
    }
}
