//! Each player in `players/<id>.json`: where they stand and look, and what they carry.

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use serde::{Deserialize, Serialize};
use typed_builder::TypedBuilder;
use voxel_assets::Items;
use voxel_world::{ItemNames, SaveWorld, SavedSlot, SavedStack, WorldSave};

use crate::{
    HotbarSelection, Inventory, LocalIdentity, LocalPlayer, Look, PhysicsPos,
    Player, PlayerIdentity, PlayerView, Velocity, ViewToRestore,
};

/// The player as saved. As a resource, it places a returning player at spawn.
#[derive(Clone, Debug, Deserialize, Resource, Serialize, TypedBuilder)]
#[serde(deny_unknown_fields)]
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
    rear_view: bool,
    /// Selected hotbar slot.
    hotbar: usize,
    /// Occupied inventory slots.
    inventory: Vec<SavedSlot>,
    /// The stack an open menu's pointer carried, which returns to the bag on load.
    #[builder(default)]
    carried: Option<SavedStack>,
    /// Occupied crafting grid cells of an open menu, which return to the bag on load.
    #[builder(default)]
    crafting: Vec<SavedSlot>,
}

type PlayerSnapshot<'a> = (
    Entity,
    &'a PlayerIdentity,
    &'a PhysicsPos,
    &'a Velocity,
    &'a Look,
    &'a Inventory,
    &'a HotbarSelection,
    Has<LocalPlayer>,
);

/// Live player state and the content and camera context needed to save it.
#[derive(SystemParam)]
pub(crate) struct PlayerRecord<'w, 's> {
    save: Option<Res<'w, WorldSave>>,
    items: Option<Res<'w, Items>>,
    players: Query<'w, 's, PlayerSnapshot<'static>, With<Player>>,
    view: Res<'w, PlayerView>,
    restore: Res<'w, ViewToRestore>,
}

impl SavedPlayer {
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

    /// Restores the player's inventory and validates the selected hotbar slot.
    pub(crate) fn possessions(
        &self,
        names: &ItemNames<'_>,
    ) -> (Inventory, HotbarSelection) {
        let bag = Inventory {
            slots: names.load_slots(&self.inventory),
            carried: self.carried.as_ref().and_then(|stack| names.load(stack)),
            crafting: names.load_slots(&self.crafting),
        };
        (bag, HotbarSelection::new(self.hotbar).unwrap_or_default())
    }

    /// Writes each player's record when the world saves.
    pub(crate) fn save(
        _event: On<'_, '_, SaveWorld>,
        record: PlayerRecord<'_, '_>,
    ) {
        let (Some(save), Some(items)) = (&record.save, &record.items) else {
            return;
        };
        let names = ItemNames(&items.0);
        for (entity, id, pos, velocity, look, bag, hotbar, local) in
            &record.players
        {
            // Only the local player's record follows the client camera.
            let view = if local {
                record.restore.0.unwrap_or(*record.view)
            } else {
                PlayerView::First
            };
            let saved = Self::builder()
                .position(pos.curr.to_array())
                .velocity(velocity.0.to_array())
                .yaw(look.yaw)
                .pitch(look.pitch)
                .rear_view(view == PlayerView::Rear)
                .hotbar(hotbar.index())
                .inventory(names.save_slots(&bag.slots))
                .carried(bag.carried.and_then(|stack| names.save(stack)))
                .crafting(names.save_slots(&bag.crafting))
                .build();
            match save.write_player(&id.0, &saved) {
                Ok(()) => tracing::debug!(
                    "saved player {} at {}",
                    id.0.as_str(),
                    pos.curr
                ),
                Err(error) => tracing::error!(
                    "cannot save player {} on entity {}: {}",
                    id.0.as_str(),
                    entity,
                    error
                ),
            }
        }
    }

    /// Loads the local player's record for the spawn system and restores its camera preference.
    pub(crate) fn restore(
        mut commands: Commands<'_, '_>,
        save: Option<Res<'_, WorldSave>>,
        local_id: Res<'_, LocalIdentity>,
        mut view: ResMut<'_, PlayerView>,
    ) {
        *view = PlayerView::default();
        let Some(save) = save else {
            return;
        };
        let saved = match save.read_player::<Self>(&local_id.0) {
            Ok(Some(saved)) => saved,
            Ok(None) => return,
            Err(error) => {
                tracing::error!(
                    "cannot read player {}, starting as a new player: {}",
                    local_id.0.as_str(),
                    error
                );
                return;
            },
        };
        if saved.rear_view {
            *view = PlayerView::Rear;
        }
        tracing::info!(
            "restored player {} at {:?} with {} inventory stacks",
            local_id.0.as_str(),
            saved.position,
            saved.inventory.len()
        );
        commands.insert_resource(saved);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A partial player file cannot supply an empty bag or a new view implicitly.
    #[test]
    fn player_snapshot_requires_inventory_and_view() {
        let player = SavedPlayer::builder()
            .position([0.; 3])
            .velocity([0.; 3])
            .yaw(0.)
            .pitch(0.)
            .rear_view(false)
            .hotbar(0)
            .inventory(Vec::new())
            .build();
        let saved = serde_json::to_value(player).unwrap();
        for field in ["rear_view", "hotbar", "inventory", "crafting"] {
            let mut incomplete = saved.clone();
            incomplete.as_object_mut().unwrap().remove(field);
            let Err(error) = serde_json::from_value::<SavedPlayer>(incomplete)
            else {
                panic!("accepted snapshot without {field}");
            };
            assert!(error.to_string().contains(field), "{error}");
        }
    }
}
