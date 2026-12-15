//! World state outside chunks, kept in `entities.json`: chest and furnace contents, ground
//! stacks and fluid ticks still waiting to run.

use std::time::Duration;

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use serde::{Deserialize, Deserializer, Serialize};
use typed_builder::TypedBuilder;
use voxel_assets::Items;
use voxel_chunk::ChunkPos;
use voxel_inventory::{Furnace, FurnaceTimers};

use super::{
    ItemNames, SaveWorld, SavedComponents, SavedSlot, SavedStack, WorldSave,
};
use crate::drops::DormantDrops;
use crate::fluid::FluidTicks;
use crate::{Chests, DroppedItem, Furnaces};

/// Contents of `entities.json`.
#[derive(Default, Deserialize, Serialize, TypedBuilder)]
#[serde(deny_unknown_fields)]
pub struct EntitiesFile {
    /// Every chest that was ever opened, with its slots.
    chests: Vec<SavedChest>,
    /// Every furnace that was ever opened, with its slots and counters.
    furnaces: Vec<SavedFurnace>,
    /// Ground stacks, loaded or parked in unloaded chunks.
    drops: Vec<SavedDrop>,
    /// Pending fluid ticks in due order: the cell and milliseconds until it falls due.
    fluid_ticks: Vec<[i32; 4]>,
}

impl EntitiesFile {
    /// Both new worlds and published checkpoints contain this file beside level.json.
    pub(super) const FILE: &str = "entities.json";
}

/// A chest's inventory at its cell.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct SavedChest {
    cell: [i32; 3],
    slots: Vec<SavedSlot>,
}

/// A furnace's slots and counters at its cell; the counters keep vanilla NBT names.
#[derive(Deserialize, Serialize, TypedBuilder)]
#[serde(deny_unknown_fields)]
struct SavedFurnace {
    cell: [i32; 3],
    slots: Vec<SavedSlot>,
    lit_time_remaining: u32,
    lit_total_time: u32,
    cooking_time_spent: u32,
    cooking_total_time: u32,
}

impl SavedFurnace {
    /// `furnace` at `cell` in its saved form.
    fn new(cell: IVec3, furnace: &Furnace, names: &ItemNames<'_>) -> Self {
        let timers = furnace.timers;
        Self::builder()
            .cell(cell.to_array())
            .slots(names.save_slots(&furnace.slots))
            .lit_time_remaining(timers.lit_time_remaining)
            .lit_total_time(timers.lit_total_time)
            .cooking_time_spent(timers.cooking_time_spent)
            .cooking_total_time(timers.cooking_total_time)
            .build()
    }

    /// The furnace this entry saved, without stacks of unknown items.
    fn load(&self, names: &ItemNames<'_>) -> Furnace {
        Furnace::new(
            names.load_slots(&self.slots),
            FurnaceTimers::builder()
                .lit_time_remaining(self.lit_time_remaining)
                .lit_total_time(self.lit_total_time)
                .cooking_time_spent(self.cooking_time_spent)
                .cooking_total_time(self.cooking_total_time)
                .build(),
        )
    }
}

/// A ground stack in motion or at rest.
#[derive(Serialize, TypedBuilder)]
struct SavedDrop {
    #[serde(flatten)]
    stack: SavedStack,
    position: [f32; 3],
    velocity: [f32; 3],
    pickup_delay: f32,
}

/// Validate the stack and motion fields together at the flat JSON boundary.
#[derive(Deserialize, TypedBuilder)]
#[serde(deny_unknown_fields)]
struct DropRecord {
    item: String,
    count: u8,
    components: SavedComponents,
    position: [f32; 3],
    velocity: [f32; 3],
    pickup_delay: f32,
}

impl<'de> Deserialize<'de> for SavedDrop {
    /// Restore the nested stack after checking the complete ground record.
    fn deserialize<D: Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
        let record: DropRecord = super::level::stack_record(input)?;
        Ok(Self::builder()
            .stack(SavedStack {
                item: record.item,
                count: record.count,
                components: record.components,
            })
            .position(record.position)
            .velocity(record.velocity)
            .pickup_delay(record.pickup_delay)
            .build())
    }
}

/// The state a save writes to `entities.json` and entering the world reads back.
#[derive(SystemParam, TypedBuilder)]
#[builder(builder_method(vis = "pub(self)"), builder_type(vis = "pub(self)"))]
pub struct WorldEntities<'w, 's> {
    #[builder(default)]
    items: Option<Res<'w, Items>>,
    #[builder(default)]
    chests: Option<ResMut<'w, Chests>>,
    #[builder(default)]
    furnaces: Option<ResMut<'w, Furnaces>>,
    #[builder(default)]
    ticks: Option<ResMut<'w, FluidTicks>>,
    // Bevy supplies this private resource during SystemParam initialization.
    #[builder(default, setter(skip))]
    dormant: Option<ResMut<'w, DormantDrops>>,
    drops: Query<'w, 's, &'static DroppedItem>,
    time: Res<'w, Time<Fixed>>,
}

impl WorldEntities<'_, '_> {
    /// The current state in its saved form.
    fn snapshot(&self, names: &ItemNames<'_>) -> EntitiesFile {
        let chests = self.chests.as_deref().map_or_else(Vec::new, |chests| {
            chests
                .iter()
                .map(|(cell, slots)| SavedChest {
                    cell: cell.to_array(),
                    slots: names.save_slots(slots),
                })
                .collect()
        });
        let furnaces =
            self.furnaces.as_deref().map_or_else(Vec::new, |furnaces| {
                furnaces
                    .iter()
                    .map(|(cell, furnace)| {
                        SavedFurnace::new(cell, furnace, names)
                    })
                    .collect()
            });
        let parked = self
            .dormant
            .as_deref()
            .into_iter()
            .flat_map(DormantDrops::parked);
        let drops = self
            .drops
            .iter()
            .chain(parked)
            .filter_map(|item| {
                Some(
                    SavedDrop::builder()
                        .stack(names.save(item.stack())?)
                        .position(item.position().to_array())
                        .velocity(item.velocity().to_array())
                        .pickup_delay(item.pickup_delay())
                        .build(),
                )
            })
            .collect();
        let fluid_ticks =
            self.ticks.as_deref().map_or_else(Vec::new, |ticks| {
                ticks
                    .pending()
                    .map(|(cell, left)| {
                        let millis =
                            i32::try_from(left.as_millis()).unwrap_or(i32::MAX);
                        [cell.x, cell.y, cell.z, millis]
                    })
                    .collect()
            });
        EntitiesFile::builder()
            .chests(chests)
            .furnaces(furnaces)
            .drops(drops)
            .fluid_ticks(fluid_ticks)
            .build()
    }

    /// Encodes world entities at the same checkpoint boundary as player records.
    pub fn checkpoint_bytes(
        &self,
        names: &ItemNames<'_>,
    ) -> Result<Vec<u8>, serde_json::Error> {
        serde_json::to_vec(&self.snapshot(names))
    }

    /// Writes `entities.json` whenever the world saves.
    pub(crate) fn save(
        _event: On<'_, '_, SaveWorld>,
        remote: Option<Res<'_, crate::RemoteWorld>>,
        save: Option<Res<'_, WorldSave>>,
        entities: WorldEntities<'_, '_>,
    ) {
        // Persistence belongs to the server for mirrored worlds.
        if remote.is_some() {
            return;
        }
        let (Some(save), Some(items)) = (save, &entities.items) else {
            return;
        };
        // The server publishes entities with players after settlement.
        if save.regions.writer.is_some() {
            return;
        }
        let file = entities.snapshot(&ItemNames(&items.0));
        let (chests, furnaces, drops, ticks) = (
            file.chests.len(),
            file.furnaces.len(),
            file.drops.len(),
            file.fluid_ticks.len(),
        );
        match save.write_json(EntitiesFile::FILE, &file) {
            Ok(()) => tracing::info!(
                "saved {} chests, {} furnaces, {} ground stacks and {} fluid ticks",
                chests,
                furnaces,
                drops,
                ticks
            ),
            Err(error) => {
                tracing::error!(
                    "cannot write {}: {}",
                    EntitiesFile::FILE,
                    error
                );
            },
        }
    }

    /// Restore persistent entities and edited terrain's fluid ticks on world entry.
    /// Stacks wait parked until their chunks load, like stacks that unloaded.
    pub(crate) fn restore(
        mut save: ResMut<'_, WorldSave>,
        mut entities: WorldEntities<'_, '_>,
    ) {
        let Some(items) = &entities.items else {
            return;
        };
        // Opening the world has already verified the complete entity snapshot.
        let Some(mut file) = save.restored_entities.take() else {
            return;
        };
        let names = ItemNames(&items.0);
        let now = entities.time.elapsed();
        if let Some(chests) = entities.chests.as_deref_mut() {
            for chest in &file.chests {
                chests.restore(
                    IVec3::from_array(chest.cell),
                    names.load_slots(&chest.slots),
                );
            }
        }
        if let Some(furnaces) = entities.furnaces.as_deref_mut() {
            for furnace in &file.furnaces {
                furnaces.restore(
                    IVec3::from_array(furnace.cell),
                    furnace.load(&names),
                );
            }
        }
        if let Some(dormant) = entities.dormant.as_deref_mut() {
            for drop in &file.drops {
                let item = names.load(&drop.stack).and_then(|stack| {
                    DroppedItem::new(
                        stack,
                        Vec3::from_array(drop.position),
                        Vec3::from_array(drop.velocity),
                    )
                });
                if let Some(item) = item {
                    dormant
                        .park_saved(item.with_pickup_delay(drop.pickup_delay));
                }
            }
        }
        if let Some(ticks) = entities.ticks.as_deref_mut() {
            // Older saves and still-loaded clean chunks can contain source ticks far
            // from the new spawn. Regeneration will seed them when their owners load.
            file.fluid_ticks.retain(|&[x, y, z, _]| {
                save.has(ChunkPos::from_world(IVec3::new(x, y, z)).0)
            });
            ticks.restore(
                now,
                file.fluid_ticks.iter().map(|&[x, y, z, millis]| {
                    let left = u64::try_from(millis).unwrap_or(0);
                    (IVec3::new(x, y, z), Duration::from_millis(left))
                }),
            );
        }
        tracing::info!(
            "restored {} chests, {} furnaces, {} ground stacks and {} fluid ticks",
            file.chests.len(),
            file.furnaces.len(),
            file.drops.len(),
            file.fluid_ticks.len()
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Check the actual flat inventory and ground-item shapes used on disk.
    #[test]
    fn flattened_stacks_require_exact_saved_fields() {
        use serde_json::{from_value, json, to_value};
        let file = json!({
            "chests": [{"cell":[0,0,0], "slots":[{
                "slot":0, "item":"horizon:stone", "count":2,
                "components":{"damage":0}
            }]}],
            "furnaces": [],
            "drops": [{
                "item":"horizon:stone", "count":1, "components":{"damage":0},
                "position":[1.0,2.0,3.0], "velocity":[0.0,0.0,0.0],
                "pickup_delay":0.5
            }],
            "fluid_ticks": []
        });
        let parsed = from_value::<EntitiesFile>(file.clone()).unwrap();
        assert_eq!(to_value(parsed).unwrap(), file);
        // A named record must not implicitly accept positional arrays.
        for (path, array) in [
            (
                "/chests/0/slots/0",
                json!([0, "horizon:stone", 2, {"damage":0}]),
            ),
            (
                "/drops/0",
                json!(["horizon:stone", 1, {"damage":0}, [1.0,2.0,3.0], [0.0,0.0,0.0], 0.5]),
            ),
        ] {
            let mut broken = file.clone();
            *broken.pointer_mut(path).unwrap() = array;
            assert!(from_value::<EntitiesFile>(broken).is_err(), "{path}");
        }
        for path in ["/chests/0/slots/0", "/drops/0"] {
            for field in ["extra", "components"] {
                let mut broken = file.clone();
                let stack =
                    broken.pointer_mut(path).unwrap().as_object_mut().unwrap();
                if field == "extra" {
                    stack.insert(field.into(), json!(42));
                } else {
                    stack.remove(field);
                }
                let Err(error) = from_value::<EntitiesFile>(broken) else {
                    panic!("accepted invalid {field} in {path}");
                };
                assert!(error.to_string().contains(field), "{error}");
            }
        }
    }

    /// Empty collections are valid, but a partial entity snapshot is not empty.
    #[test]
    fn all_entity_collections_are_required() {
        let saved = serde_json::to_value(EntitiesFile::default()).unwrap();
        for field in ["chests", "furnaces", "drops", "fluid_ticks"] {
            let mut incomplete = saved.clone();
            incomplete.as_object_mut().unwrap().remove(field);
            let Err(error) = serde_json::from_value::<EntitiesFile>(incomplete)
            else {
                panic!("accepted snapshot without {field}");
            };
            assert!(error.to_string().contains(field), "{error}");
        }
    }
}
