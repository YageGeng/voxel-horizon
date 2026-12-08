//! The player in `player.json`: where they stand and look, and what they carry.

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use serde::{Deserialize, Serialize};
use typed_builder::TypedBuilder;
use voxel_assets::Items;
use voxel_world::{ItemNames, SaveWorld, SavedSlot, SavedStack, WorldSave};

use crate::spawn::{SpawnSite, StarterChest};
use crate::{
    HotbarSelection, Inventory, Look, PhysicsPos, Player, PlayerView, Velocity,
};

/// The player as saved. As a resource, it places a returning player at spawn.
#[derive(Clone, Debug, Deserialize, Resource, Serialize, TypedBuilder)]
pub(crate) struct SavedPlayer {
    /// Feet position.
    position: [f32; 3],
    /// Velocity in blocks per second.
    velocity: [f32; 3],
    /// View rotation about +Y.
    yaw: f32,
    /// View rotation up and down.
    pitch: f32,
    /// Whether the camera follows from behind.
    #[serde(default)]
    rear_view: bool,
    /// Selected hotbar slot.
    #[serde(default)]
    hotbar: usize,
    /// Occupied inventory slots.
    #[serde(default)]
    inventory: Vec<SavedSlot>,
    /// The stack an open menu's pointer carried, which returns to the bag on load.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[builder(default)]
    carried: Option<SavedStack>,
    /// Occupied crafting grid cells of an open menu, which return to the bag on load.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[builder(default)]
    crafting: Vec<SavedSlot>,
    /// The world's spawn cell, around which the starter chest is placed.
    spawn: [i32; 3],
    /// Whether the starter chest still waits for its terrain.
    #[serde(default)]
    starter_chest: bool,
}

/// Optional starting items by id for custom scenarios. Survival worlds start empty.
#[derive(Clone, Debug, Default, Resource)]
pub struct StarterItems(pub Vec<String>);

/// What the player's save writes and entering a world restores.
#[derive(SystemParam)]
pub(crate) struct PlayerRecord<'w, 's> {
    save: Option<Res<'w, WorldSave>>,
    items: Option<Res<'w, Items>>,
    player: Query<
        'w,
        's,
        (&'static PhysicsPos, &'static Velocity, &'static Look),
        With<Player>,
    >,
    inventory: ResMut<'w, Inventory>,
    hotbar: ResMut<'w, HotbarSelection>,
    view: ResMut<'w, PlayerView>,
    /// While knapping holds the eyes, the save keeps the view from before.
    knapping: Option<Res<'w, crate::Knapping>>,
    spawn: Option<Res<'w, SpawnSite>>,
    starter: Option<Res<'w, StarterChest>>,
}

impl SavedPlayer {
    /// File name inside the world's folder.
    const FILE: &str = "player.json";

    /// Where the returning player's feet go.
    pub(crate) fn position(&self) -> Vec3 {
        Vec3::from_array(self.position)
    }

    /// The returning player's view direction and motion.
    pub(crate) fn motion(&self) -> (Look, Velocity) {
        (
            Look {
                yaw: self.yaw,
                pitch: self.pitch,
            },
            Velocity(Vec3::from_array(self.velocity)),
        )
    }

    /// Writes `player.json` whenever the world saves, once the player exists.
    pub(crate) fn save(
        _event: On<'_, '_, SaveWorld>,
        record: PlayerRecord<'_, '_>,
    ) {
        let (Some(save), Some(items), Some(spawn)) =
            (&record.save, &record.items, &record.spawn)
        else {
            return;
        };
        let Ok((pos, velocity, look)) = record.player.single() else {
            tracing::debug!("no player to save yet");
            return;
        };
        let names = ItemNames(&items.0);
        let (view, pitch) = record
            .knapping
            .as_deref()
            .and_then(crate::Knapping::view_to_save)
            .unwrap_or((*record.view, look.pitch));
        // Knapping progress is transient. Reloading abandons the flake, but an
        // autosave must leave the live session free to finish or cancel once.
        let slots = &record.inventory.slots;
        let inventory = match record.knapping.as_deref() {
            Some(state @ crate::Knapping::Striking(..)) => {
                let mut snapshot = slots.clone();
                state.settle_core(&mut snapshot);
                names.save_slots(&snapshot)
            }
            _ => names.save_slots(slots),
        };
        let saved = Self::builder()
            .position(pos.curr.to_array())
            .velocity(velocity.0.to_array())
            .yaw(look.yaw)
            .pitch(pitch)
            .rear_view(view == PlayerView::Rear)
            .hotbar(record.hotbar.index())
            .inventory(inventory)
            .carried(
                record.inventory.carried.and_then(|stack| names.save(stack)),
            )
            .crafting(names.save_slots(&record.inventory.crafting))
            .spawn(spawn.0.to_array())
            .starter_chest(record.starter.is_some())
            .build();
        match save.write_json(Self::FILE, &saved) {
            Ok(()) => tracing::info!("saved the player at {}", pos.curr),
            Err(error) => {
                tracing::error!("cannot write {}: {}", Self::FILE, error);
            }
        }
    }

    /// On entering a world, puts a saved player's belongings, view and spawn back and
    /// keeps the placement for spawning. A new player gets any scenario-specific items.
    pub(crate) fn restore(
        mut commands: Commands<'_, '_>,
        mut record: PlayerRecord<'_, '_>,
        starter: Option<Res<'_, StarterItems>>,
    ) {
        let Some(items) = record.items.as_ref().map(|items| &items.0) else {
            return;
        };
        let saved = match record
            .save
            .as_deref()
            .map(|save| save.read_json::<Self>(Self::FILE))
        {
            Some(Ok(saved)) => saved,
            Some(Err(error)) => {
                tracing::error!(
                    "cannot read {}, starting as a new player: {}",
                    Self::FILE,
                    error
                );
                None
            }
            None => None,
        };
        let Some(saved) = saved else {
            // The view chosen in a previous world does not carry over.
            *record.view = PlayerView::default();
            let Some(starter) = starter else {
                tracing::debug!("starting a new player without starter items");
                return;
            };
            for name in &starter.0 {
                let item = name.parse().ok().and_then(|id| items.by_name(&id));
                let Some(item) = item else {
                    tracing::warn!(
                        "content pack has no {}, starting without it",
                        name
                    );
                    continue;
                };
                if record.inventory.collect_one(item) {
                    tracing::info!("starting the world holding {}", name);
                }
            }
            return;
        };
        let names = ItemNames(items);
        record.inventory.slots = names.load_slots(&saved.inventory);
        record.inventory.carried =
            saved.carried.as_ref().and_then(|stack| names.load(stack));
        record.inventory.crafting = names.load_slots(&saved.crafting);
        *record.hotbar = HotbarSelection::new(saved.hotbar).unwrap_or_default();
        *record.view = if saved.rear_view {
            PlayerView::Rear
        } else {
            PlayerView::First
        };
        // A pending starter chest searches the spawn again, which finds the same cell.
        if !saved.starter_chest {
            commands.insert_resource(SpawnSite(IVec3::from_array(saved.spawn)));
        }
        tracing::info!(
            "restored the player at {:?} with {} inventory stacks",
            saved.position,
            saved.inventory.len()
        );
        commands.insert_resource(saved);
    }
}
