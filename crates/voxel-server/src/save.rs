//! Coordinates player settlement with publication of the server's world snapshot.

use std::collections::BTreeMap;

use bevy::{ecs::system::SystemParam, prelude::*};
use serde::{Deserialize, Serialize};
use typed_builder::TypedBuilder;
use voxel_assets::Items;
use voxel_protocol::PlayerId;
use voxel_world::{
    CheckpointReady, ExitCheckpoint, ItemNames, SaveError, SavedSlot,
    SavedStack, WorldEntities, WorldSave,
};

use crate::{ServerPlayer, sessions::ServerSessions};

/// The durable subset of an authenticated player including items temporarily held outside the inventory.
#[derive(Deserialize, Serialize, TypedBuilder)]
#[serde(deny_unknown_fields)]
pub(crate) struct SavedServerPlayer {
    appearance: voxel_protocol::PlayerAppearanceWire,
    position: [f32; 3],
    velocity: [f32; 3],
    yaw: f32,
    pitch: f32,
    hotbar: u8,
    inventory: Vec<SavedSlot>,
    #[builder(default)]
    carried: Option<SavedStack>,
    #[builder(default)]
    crafting: Vec<SavedSlot>,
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
        // Return the private crafting grid and cursor when reconnecting with closed menus.
        for stack in self
            .carried
            .iter()
            .chain(self.crafting.iter().map(|slot| &slot.stack))
            .filter_map(|stack| names.load(stack))
        {
            player.give(stack, commands);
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
    // Track attempts even when publication fails and the previous success stays current.
    metrics: ResMut<'w, crate::metrics::ServerTickMetrics>,
}

impl ServerCheckpoint<'_, '_> {
    /// Captures online ownership at the world checkpoint boundary without closing menus.
    pub(crate) fn publish(
        event: On<'_, '_, CheckpointReady>,
        mut ctx: ServerCheckpoint<'_, '_>,
        exit: Option<ResMut<'_, ExitCheckpoint>>,
    ) {
        // Exclude idle time between the chunk observer and this deferred command.
        let started = event.resume();
        let result = ctx.commit(event.wait, started);
        ctx.metrics
            .record(crate::metrics::Phase::Save, started.elapsed());
        let published = match result {
            Ok(None) => return,
            Ok(Some(generation)) => {
                ctx.sessions.offline.clear();
                tracing::info!("committed world checkpoint {}", generation);
                Ok(generation)
            },
            Err(error) => {
                tracing::error!("cannot commit world checkpoint: {}", error);
                Err(error)
            },
        };
        // An earlier disconnect or background success cannot stand in for this exit attempt.
        if event.wait
            && let Some(mut exit) = exit
        {
            exit.0 = Some(published);
        }
    }

    /// Encodes dirty offline records and online records at the same simulation boundary.
    fn commit(
        &mut self,
        wait: bool,
        started: std::time::Instant,
    ) -> Result<Option<u64>, SaveError> {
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
        // Keep capture and publication together so validated snapshots never reparse their
        // own JSON. Only a completed synchronous generation releases offline ownership.
        self.save.publish_entities(
            &self.entities,
            &names,
            records,
            wait,
            started,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Reconnecting requires the complete appearance and crafting record.
    #[test]
    fn server_checkpoint_requires_player_state() {
        let player = SavedServerPlayer::builder()
            .appearance(default())
            .position([0.; 3])
            .velocity([0.; 3])
            .yaw(0.)
            .pitch(0.)
            .hotbar(0)
            .inventory(Vec::new())
            .on_ground(false)
            .in_water(false)
            .build();
        let saved = serde_json::to_value(player).unwrap();
        for field in ["appearance", "crafting"] {
            let mut incomplete = saved.clone();
            incomplete.as_object_mut().unwrap().remove(field);
            let Err(error) =
                serde_json::from_value::<SavedServerPlayer>(incomplete)
            else {
                panic!("accepted snapshot without {field}");
            };
            assert!(error.to_string().contains(field), "{error}");
        }
    }
}
