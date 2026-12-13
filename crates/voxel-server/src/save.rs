//! Coordinates player settlement with publication of the server's world snapshot.

use std::collections::BTreeMap;

use bevy::{ecs::system::SystemParam, prelude::*};
use serde::{Deserialize, Serialize};
use typed_builder::TypedBuilder;
use voxel_assets::Items;
use voxel_protocol::PlayerId;
use voxel_world::{
    CheckpointReady, ItemNames, SaveError, SavedSlot, SavedStack,
    WorldEntities, WorldSave,
};

use crate::{ServerPlayer, sessions::ServerSessions};

/// The durable subset of an authenticated player including items temporarily held outside the inventory.
#[derive(Deserialize, Serialize, TypedBuilder)]
pub(crate) struct SavedServerPlayer {
    // Older checkpoints predate appearance replication.
    #[serde(default)]
    appearance: voxel_protocol::PlayerAppearanceWire,
    position: [f32; 3],
    velocity: [f32; 3],
    yaw: f32,
    pitch: f32,
    hotbar: u8,
    inventory: Vec<SavedSlot>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[builder(default)]
    carried: Option<SavedStack>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[builder(default)]
    crafting: Vec<SavedSlot>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[builder(default)]
    knapping_return: Option<SavedStack>,
    on_ground: bool,
    in_water: bool,
}

impl SavedServerPlayer {
    /// Captures motion and stable item names independently of a network connection.
    pub(crate) fn capture(
        player: &ServerPlayer,
        names: &ItemNames<'_>,
    ) -> Self {
        Self::builder()
            .appearance(player.appearance.clone())
            .position(player.motion.position.to_array())
            .velocity(player.motion.velocity.to_array())
            .yaw(player.yaw)
            .pitch(player.pitch)
            .hotbar(player.hotbar)
            .inventory(names.save_slots(&player.inventory))
            // Record private ownership without interrupting the live interaction.
            .carried(player.carried.and_then(|stack| names.save(stack)))
            .crafting(names.save_slots(&player.grid))
            .knapping_return(player.knapping.as_ref().and_then(|flake| names.save(flake.returnable_core()?)))
            .on_ground(player.motion.on_ground)
            .in_water(player.motion.in_water)
            .build()
    }

    /// Restores state onto a new connection while leaving input sequence numbers fresh.
    pub(crate) fn restore(
        &self,
        player: &mut ServerPlayer,
        names: &ItemNames<'_>,
        commands: &mut Commands<'_, '_>,
    ) {
        player.motion.position = self.position.into();
        player.motion.velocity = self.velocity.into();
        player.motion.on_ground = self.on_ground;
        player.motion.in_water = self.in_water;
        player.appearance.clone_from(&self.appearance);
        player.yaw = self.yaw;
        player.pitch = self.pitch;
        player.hotbar = self.hotbar.min(8);
        player.inventory = names.load_slots(&self.inventory);
        // A fresh connection starts with closed menus and no reserved knapping core.
        for stack in self
            .carried
            .iter()
            .chain(self.crafting.iter().map(|slot| &slot.stack))
            .filter_map(|stack| names.load(stack))
        {
            player.give(stack, commands);
        }
        if let Some(core) = self
            .knapping_return
            .as_ref()
            .and_then(|stack| names.load(stack))
        {
            player.return_core(core, commands);
        }
    }
}

#[derive(SystemParam, TypedBuilder)]
pub(crate) struct ServerCheckpoint<'w, 's> {
    save: ResMut<'w, WorldSave>,
    entities: WorldEntities<'w, 's>,
    sessions: ResMut<'w, ServerSessions>,
    players: Query<'w, 's, &'static ServerPlayer>,
    items: Res<'w, Items>,
}

impl ServerCheckpoint<'_, '_> {
    /// Captures online ownership at the world checkpoint boundary without closing menus.
    pub(crate) fn publish(
        event: On<'_, '_, CheckpointReady>,
        mut ctx: ServerCheckpoint<'_, '_>,
    ) {
        match ctx.commit(event.wait) {
            Ok(None) => {},
            Ok(Some(generation)) => {
                ctx.sessions.offline.clear();
                tracing::info!("committed world checkpoint {}", generation);
            },
            Err(error) => {
                tracing::error!("cannot commit world checkpoint: {}", error)
            },
        }
    }

    /// Encodes dirty offline records and online records at the same simulation boundary.
    fn commit(&mut self, wait: bool) -> Result<Option<u64>, SaveError> {
        let names = ItemNames(&self.items.0);
        let mut records = BTreeMap::<PlayerId, Vec<u8>>::new();
        for (id, player) in &self.sessions.offline {
            records.insert(id.clone(), serde_json::to_vec(player)?);
        }
        for player in &self.players {
            records.insert(
                player.id.clone(),
                serde_json::to_vec(&SavedServerPlayer::capture(
                    player, &names,
                ))?,
            );
        }
        let entities = self.entities.checkpoint_bytes(&names)?;
        // Offline ownership is released only after a synchronous disconnect barrier succeeds.
        if !wait {
            self.save.queue_checkpoint(entities, records)?;
            return Ok(None);
        }
        let level = self.save.level().clone();
        self.save
            .commit_checkpoint(&level, &entities, &records)
            .map(Some)
    }
}
