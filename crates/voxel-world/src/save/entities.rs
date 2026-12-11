//! World state outside chunks, kept in `entities.json`: chest and furnace contents, ground
//! stacks and fluid ticks still waiting to run.

use std::time::Duration;

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use serde::{Deserialize, Serialize};
use typed_builder::TypedBuilder;
use voxel_assets::Items;
use voxel_inventory::{Furnace, FurnaceTimers};

use super::{ItemNames, SaveWorld, SavedSlot, SavedStack, WorldSave};
use crate::drops::DormantDrops;
use crate::fluid::FluidTicks;
use crate::{Chests, DroppedItem, Furnaces};

/// Contents of `entities.json`.
#[derive(Default, Deserialize, Serialize, TypedBuilder)]
pub struct EntitiesFile {
    /// Every chest that was ever opened, with its slots.
    #[serde(default)]
    chests: Vec<SavedChest>,
    /// Every furnace that was ever opened, with its slots and counters.
    #[serde(default)]
    furnaces: Vec<SavedFurnace>,
    /// Ground stacks, loaded or parked in unloaded chunks.
    #[serde(default)]
    drops: Vec<SavedDrop>,
    /// Pending fluid ticks in due order: the cell and milliseconds until it falls due.
    #[serde(default)]
    fluid_ticks: Vec<[i32; 4]>,
}

/// A chest's inventory at its cell.
#[derive(Deserialize, Serialize)]
struct SavedChest {
    cell: [i32; 3],
    slots: Vec<SavedSlot>,
}

/// A furnace's slots and counters at its cell; the counters keep vanilla NBT names.
#[derive(Deserialize, Serialize, TypedBuilder)]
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
#[derive(Deserialize, Serialize, TypedBuilder)]
struct SavedDrop {
    #[serde(flatten)]
    stack: SavedStack,
    position: [f32; 3],
    velocity: [f32; 3],
    pickup_delay: f32,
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
    /// File name inside the world's folder.
    const FILE: &str = "entities.json";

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

    /// Encodes the same world entities used by legacy saves in a coordinated checkpoint.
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
        match save.write_json(Self::FILE, &file) {
            Ok(()) => tracing::info!(
                "saved {} chests, {} furnaces, {} ground stacks and {} fluid ticks",
                chests,
                furnaces,
                drops,
                ticks
            ),
            Err(error) => {
                tracing::error!("cannot write {}: {}", Self::FILE, error);
            },
        }
    }

    /// Puts the saved chests, furnaces, ground stacks and fluid ticks back when a saved world is
    /// entered. Stacks wait parked until their chunks load, like stacks that unloaded.
    pub(crate) fn restore(
        mut save: ResMut<'_, WorldSave>,
        mut entities: WorldEntities<'_, '_>,
    ) {
        let Some(items) = &entities.items else {
            return;
        };
        // Open already verified and decoded the manifest's immutable entity snapshot.
        let file = if let Some(file) = save.restored_entities.take() {
            file
        } else {
            match save.read_json::<EntitiesFile>(
                save.checkpoint.as_ref().map_or(Self::FILE, |c| &c.entities),
            ) {
                Ok(file) => file.unwrap_or_default(),
                Err(error) => {
                    tracing::error!("cannot restore {}: {}", Self::FILE, error);
                    return;
                },
            }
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
