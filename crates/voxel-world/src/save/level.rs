//! The world's description in `level.json`, and item stacks saved by name.

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use typed_builder::TypedBuilder;
use voxel_assets::ItemRegistry;
use voxel_inventory::{Container, ItemComponents, ItemStack};

use super::SaveError;

/// Name, seed and play times of a saved world.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TypedBuilder)]
pub struct Level {
    /// Format version; worlds from other versions are refused.
    #[builder(default = Level::VERSION)]
    pub version: u32,
    /// Regenerate clean regions only with the same base terrain rules.
    #[serde(default = "Level::first_regional_revision")]
    #[builder(default=voxel_worldgen::TERRAIN_REVISION)]
    pub terrain_revision: u32,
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
    /// The time of day in game ticks, like vanilla `DayTime`; a new world starts at its
    /// first sunrise.
    #[builder(default)]
    pub day_time: u64,
    /// Chosen spawn cell, shared by every new player in this world.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[builder(default)]
    pub spawn: Option<[i32; 3]>,
    /// Whether the starter chest still waits for its terrain.
    #[serde(default)]
    #[builder(default)]
    pub starter_chest: bool,
}

impl Level {
    /// Regional terrain cannot be stitched onto columns from a finite-map save.
    pub const VERSION: u32 = 3;
    /// File name inside the world's folder.
    pub(crate) const FILE: &str = "level.json";

    /// Earlier format-three saves were produced by the first regional sampler.
    fn first_regional_revision() -> u32 {
        1
    }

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
    /// [`SaveError`] when the file is missing, malformed or from another version.
    pub fn read(dir: &Path) -> Result<Self, SaveError> {
        let mut level: Self =
            serde_json::from_slice(&std::fs::read(dir.join(Self::FILE))?)?;
        if level.version != Self::VERSION {
            let error = SaveError::Corrupt(format!(
                "unsupported world format {}; expected {}",
                level.version,
                Self::VERSION
            ));
            tracing::warn!("cannot open world at {}: {}", dir.display(), error);
            return Err(error);
        }
        // Revisions two and three share the current height and drainage model.
        // Leave stored edits intact and apply current habitats to unmodified terrain.
        if matches!(level.terrain_revision, 2 | 3) {
            level.terrain_revision = 4;
        }
        if level.terrain_revision != voxel_worldgen::TERRAIN_REVISION {
            return Err(SaveError::Corrupt(format!(
                "unsupported terrain revision {}, expected {}",
                level.terrain_revision,
                voxel_worldgen::TERRAIN_REVISION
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
    /// The stack's own data; left out while every component keeps its default.
    #[serde(default, skip_serializing_if = "SavedComponents::is_default")]
    pub components: SavedComponents,
}

/// A stack's components as saved, like vanilla `components` map.
#[derive(
    Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize,
)]
pub struct SavedComponents {
    /// Wear; see [`ItemComponents::damage`].
    pub damage: u16,
}

impl SavedComponents {
    /// Whether nothing differs from a new stack, so the file can leave it out.
    fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

impl From<ItemComponents> for SavedComponents {
    /// The saved form of a stack's components.
    fn from(components: ItemComponents) -> Self {
        Self {
            damage: components.damage,
        }
    }
}

impl From<SavedComponents> for ItemComponents {
    /// The components a saved stack had.
    fn from(saved: SavedComponents) -> Self {
        Self {
            damage: saved.damage,
        }
    }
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
            components: stack.components.into(),
        })
    }

    /// The stack `saved` names, `None` with a warning when the pack no longer has the item,
    /// and `None` for a stack the item cannot hold.
    #[must_use]
    pub fn load(&self, saved: &SavedStack) -> Option<ItemStack> {
        // The two historical family names always denoted these species. Resolve
        // them only at the save boundary, independent of the current sprite order.
        let name = match saved.item.as_str() {
            "horizon:veloren_decor" => "horizon:veloren_decor/anvil",
            "horizon:veloren_flora" => "horizon:veloren_flora/shortgrass",
            other => other,
        };
        let item = name.parse().ok().and_then(|name| self.0.by_name(&name));
        let Some(item) = item else {
            tracing::warn!(
                "dropping {} saved {} that this content pack lacks",
                saved.count,
                saved.item
            );
            return None;
        };
        let stack = ItemStack {
            components: saved.components.into(),
            ..ItemStack::new(item, saved.count)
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
