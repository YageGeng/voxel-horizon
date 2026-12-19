//! The world's description in `level.json`, and item stacks saved by name.

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Deserializer, Serialize};
use typed_builder::TypedBuilder;
use voxel_assets::ItemRegistry;
use voxel_core::ResourceLocation;
use voxel_inventory::{Container, ItemComponents, ItemStack};

use super::SaveError;

/// Name, seed and play times of a saved world.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TypedBuilder)]
#[serde(deny_unknown_fields)]
pub struct Level {
    /// Format version; worlds from other versions are refused.
    #[builder(default = Level::VERSION)]
    pub version: u32,
    /// Regenerate clean regions only with the same base terrain rules.
    #[builder(default = voxel_worldgen::TERRAIN_REVISION)]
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
    /// Absolute solar clock, initialized to the first morning.
    #[builder(default = voxel_core::DayTime::START)]
    pub day_time: u64,
    /// Chosen spawn cell, shared by every new player in this world.
    #[builder(default)]
    pub spawn: Option<[i32; 3]>,
    /// Whether the starter chest still waits for its terrain.
    #[builder(default)]
    pub starter_chest: bool,
}

impl Level {
    /// Format eight stores worlds whose chunk layers span Y 0..1024. Format seven
    /// bound every published region to the same checkpoint as the inventories
    /// and wildlife, so a lost edit cannot silently regenerate.
    pub const VERSION: u32 = 8;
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
    /// [`SaveError`] when the file is missing, malformed or from another version.
    pub fn read(dir: &Path) -> Result<Self, SaveError> {
        // A level alias into the working tree would disappear on the next writer setup.
        let bytes = super::read_regular(&dir.join(Self::FILE))?;
        let level = serde_json::from_slice::<Self>(&bytes);
        // Old headers may predate terrain_revision. Recover only their format for the
        // diagnostic, without making any field optional in the current schema.
        let (version, revision) = match &level {
            Ok(level) => (level.version, Some(level.terrain_revision)),
            Err(_) => {
                #[derive(Deserialize)]
                struct Header {
                    version: u32,
                }
                let header: Header = serde_json::from_slice(&bytes)?;
                (header.version, None)
            },
        };
        let mut mismatches = Vec::new();
        if version != Self::VERSION {
            mismatches.push(format!(
                "unsupported world format {version}, expected {}",
                Self::VERSION
            ));
        }
        if let Some(revision) = revision
            && revision != voxel_worldgen::TERRAIN_REVISION
        {
            mismatches.push(format!(
                "unsupported terrain revision {revision}, expected {}",
                voxel_worldgen::TERRAIN_REVISION
            ));
        }
        if !mismatches.is_empty() {
            let error = SaveError::Corrupt(format!(
                "{}. No automatic migration. Original files kept.",
                mismatches.join(", ")
            ));
            tracing::warn!("cannot open world at {}: {}", dir.display(), error);
            return Err(error);
        }
        Ok(level?)
    }
}

/// The item name is stable across registry enumeration orders.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SavedStack {
    /// Item id, such as `horizon:stone_pickaxe`.
    pub item: String,
    /// Number of items.
    pub count: u8,
    /// The stack's persistent components, including zero wear.
    pub components: SavedComponents,
}

/// A stack's components as saved, like vanilla `components` map.
#[derive(
    Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize,
)]
#[serde(deny_unknown_fields)]
pub struct SavedComponents {
    /// Wear; see [`ItemComponents::damage`].
    pub damage: u16,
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
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct SavedSlot {
    /// Slot index.
    pub slot: usize,
    /// What the slot holds.
    #[serde(flatten)]
    pub stack: SavedStack,
}

/// Decode the exact flat object on disk. A flattened nested deserializer
/// cannot enforce the outer record's unknown-field policy.
#[derive(Deserialize, TypedBuilder)]
#[serde(deny_unknown_fields)]
struct SlotRecord {
    slot: usize,
    item: String,
    count: u8,
    components: SavedComponents,
}

/// Stacks, animals and manifest records all require named JSON objects.
/// Serde also accepts positional arrays, so enter through the map API
/// and forward fields directly without allocating an intermediate JSON tree.
pub(super) fn named_record<'de, T: Deserialize<'de>, D: Deserializer<'de>>(
    input: D,
) -> Result<T, D::Error> {
    use serde::de::{MapAccess, Visitor, value::MapAccessDeserializer};
    use std::marker::PhantomData;

    struct Record<T>(PhantomData<T>);

    impl<'de, T: Deserialize<'de>> Visitor<'de> for Record<T> {
        type Value = T;

        /// Explain malformed arrays or scalars at the record boundary.
        fn expecting(
            &self,
            f: &mut std::fmt::Formatter<'_>,
        ) -> std::fmt::Result {
            f.write_str("a named save object")
        }

        /// Preserve duplicate and unknown field checks on the original stream.
        fn visit_map<M: MapAccess<'de>>(self, map: M) -> Result<T, M::Error> {
            T::deserialize(MapAccessDeserializer::new(map))
        }
    }

    input.deserialize_map(Record(PhantomData))
}

impl<'de> Deserialize<'de> for SavedSlot {
    /// Move the validated fields into the shared inventory representation.
    fn deserialize<D: Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
        // Keep flattened slots on the map-only path shared with checkpoint metadata.
        let record: SlotRecord = named_record(input)?;
        Ok(Self {
            slot: record.slot,
            stack: SavedStack {
                item: record.item,
                count: record.count,
                components: record.components,
            },
        })
    }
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

    /// Resolve only fully qualified item IDs written by this save format.
    #[must_use]
    pub fn load(&self, saved: &SavedStack) -> Option<ItemStack> {
        let item = saved
            .item
            .split_once(':')
            .and_then(|(namespace, path)| {
                ResourceLocation::new(namespace, path).ok()
            })
            .and_then(|name| self.0.by_name(&name));
        let Some(item) = item else {
            tracing::warn!(
                "ignoring {} items with an invalid or unknown saved ID {}",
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

#[cfg(test)]
mod tests {
    use super::*;

    /// The reader requires the complete current shape even when the version number matches.
    #[test]
    fn level_and_stacks_require_the_current_schema() {
        let level = Level::builder().name("test".into()).seed(7).build();
        let encoded = serde_json::to_value(&level).unwrap();
        for key in ["terrain_revision", "starter_chest"] {
            let mut incomplete = encoded.clone();
            incomplete.as_object_mut().unwrap().remove(key);
            let error =
                serde_json::from_value::<Level>(incomplete).unwrap_err();
            assert!(error.to_string().contains(key), "{error}");
        }
        let mut extra = encoded;
        extra["retired"] = true.into();
        serde_json::from_value::<Level>(extra).expect_err("unknown field");
        serde_json::from_str::<SavedStack>(
            r#"{"item":"horizon:stone","count":1}"#,
        )
        .expect_err("missing components");
        serde_json::from_str::<SavedStack>(
            r#"{"item":"horizon:stone","count":1,"components":{"damage":0},"extra":0}"#,
        )
        .expect_err("unknown stack field");
    }

    /// Opening an incompatible world must fail before any files are rewritten.
    #[test]
    fn incompatible_world_and_terrain_revisions_are_rejected() {
        let dir = std::env::temp_dir()
            .join(format!("vh-incompatible-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(Level::FILE);
        for (version, terrain, reason) in [
            (
                Level::VERSION - 1,
                voxel_worldgen::TERRAIN_REVISION,
                "unsupported world format",
            ),
            (
                Level::VERSION,
                voxel_worldgen::TERRAIN_REVISION - 1,
                "unsupported terrain revision",
            ),
        ] {
            let level = Level::builder()
                .version(version)
                .terrain_revision(terrain)
                .name("earlier".into())
                .seed(7)
                .build();
            let encoded = serde_json::to_vec(&level).unwrap();
            std::fs::write(&path, &encoded).unwrap();
            assert!(
                Level::read(&dir).unwrap_err().to_string().contains(reason)
            );
            assert_eq!(std::fs::read(&path).unwrap(), encoded);
        }
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }
}
