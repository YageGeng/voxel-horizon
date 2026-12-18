//! Applies a single server connection to the client ECS world.

mod avatars;
mod block_receipts;
mod containers;
mod membership;
mod outbound;
mod possessions;
mod terrain;
// Keep animal session state distinct from drops and avatar membership.
mod wildlife;

use super::RemoteInterpolator;
use bevy::prelude::*;
use std::collections::{HashMap, VecDeque};
use terrain::TerrainInbox;
use typed_builder::TypedBuilder;
use voxel_core::{DayTime, GameState};
use voxel_net::{ClientEvent, NetClient};
use voxel_protocol::*;
use voxel_server::ServerHandle;
use voxel_ui::{LanHostStatus, MultiplayerMenu};
use voxel_world::{Forecast, RemoteSpawn, RemoteWorld};

/// Owns the transport, optional simulation thread and replicated identities until world exit.
#[derive(Resource, TypedBuilder)]
pub struct NetSession {
    pub(super) client: Box<dyn NetClient>,
    #[builder(default)]
    pub(super) integrated: Option<ServerHandle>,
    #[builder(default, setter(skip))]
    possessions: possessions::Possessions,
    #[builder(default, setter(skip))]
    avatars: avatars::RemoteAvatars,
    #[builder(default)]
    open_menu: Option<(ContainerKind, IVec3, u64)>,
    #[builder(default)]
    players: HashMap<PlayerId, Entity>,
    /// Absent until the server accepts the handshake.
    #[builder(default)]
    epoch: Option<ChunkEpoch>,
    #[builder(default)]
    pub(super) authority: Option<PlayerSnapshot>,
    #[builder(default)]
    pending_controls: VecDeque<ControlC2S>,
    /// Only this connection may match its ordered block acknowledgements.
    #[builder(default, setter(skip))]
    block_receipts: block_receipts::BlockReceipts,
    #[builder(default)]
    last_tick: Option<Tick>,
    /// Independent bulk streams can arrive before the ordered Welcome.
    #[builder(default)]
    early: Vec<StreamS2C>,
    #[builder(default, setter(skip))]
    terrain: TerrainInbox,
    #[builder(default, setter(skip))]
    wildlife: wildlife::Wildlife,
}

impl NetSession {
    /// Creates a session waiting for its first Welcome.
    pub(super) fn new(
        client: Box<dyn NetClient>,
        integrated: Option<ServerHandle>,
    ) -> Self {
        Self::builder()
            .client(client)
            .integrated(integrated)
            .build()
    }

    /// Applies a frame's messages in delivery order with immediate ECS visibility.
    pub(super) fn poll(world: &mut World) {
        let result =
            world.resource_scope(|world, mut session: Mut<'_, Self>| {
                let result = session.receive(world);
                if result.is_err() {
                    // Release workers immediately, even when state exit runs next frame.
                    session.terrain = TerrainInbox::default();
                }
                result
            });
        if let Err(reason) = result {
            super::ClientNetPlugin::failed(world, reason);
        }
    }

    /// Drains the transport before fixed-step corrections and terrain presentation.
    fn receive(&mut self, world: &mut World) -> Result<(), String> {
        let mut events = Vec::new();
        self.client.poll_events(&mut events);
        for event in events {
            match event {
                // An integrated endpoint orders shared snapshots after the Welcome.
                ClientEvent::SharedColumn { epoch, column } => {
                    if self.epoch == Some(epoch) {
                        self.terrain.enqueue(column)?;
                    }
                },
                ClientEvent::Control(control) => {
                    self.control(world, control)?
                },
                ClientEvent::Stream(StreamS2C::YsmPackChunk {
                    pack_hash,
                    offset,
                    total_len,
                    data,
                }) => {
                    self.avatars.chunk(pack_hash, offset, total_len, data)?;
                },
                ClientEvent::Stream(stream) if self.epoch.is_some() => {
                    self.terrain_frame(world, stream)?
                },
                ClientEvent::Stream(stream) if self.early.len() < 32 => {
                    self.early.push(stream)
                },
                ClientEvent::Stream(_) => {
                    return Err("too much terrain before Welcome".into());
                },
                ClientEvent::Datagram(DatagramS2C::WorldSnapshot {
                    server_tick,
                    players,
                }) => self.snapshot(world, server_tick, players),
                ClientEvent::Datagram(DatagramS2C::DropsSnapshot {
                    server_tick,
                    drops,
                }) => self.possessions.poses(world, server_tick, drops),
                ClientEvent::Datagram(DatagramS2C::AnimalsSnapshot {
                    server_tick,
                    animals,
                }) => self.wildlife.poses(world, server_tick, animals),
                ClientEvent::Disconnected(reason) => return Err(reason),
            }
        }
        self.sync_avatars(world)?;
        self.possessions.apply_inventory(world);
        self.terrain.install_ready(world)?;
        // Queued baselines and edits can cross even on the integrated transport.
        self.replay_deltas(world)?;
        if world.resource::<State<GameState>>().get() == &GameState::Title {
            self.enter_when_ready(world);
        }
        Ok(())
    }

    /// Handles ordered roster, clock and world-entry updates.
    fn control(
        &mut self,
        world: &mut World,
        control: ControlS2C,
    ) -> Result<(), String> {
        match control {
            ControlS2C::Welcome { .. }
            | ControlS2C::Reject { .. }
            | ControlS2C::PlayerJoined { .. }
            | ControlS2C::PlayerLeft { .. } => {
                self.membership(world, control)?
            },
            ControlS2C::YsmCatalog { packs } if self.epoch.is_some() => {
                self.avatars.catalog(world, packs)?;
            },
            ControlS2C::PlayerActionUpdated { player_id, action } => {
                if let Some(&entity) = self.players.get(&player_id)
                    && let Some(tick) = self.last_tick
                {
                    self.avatars
                        .action(world, entity, player_id, action, tick)?;
                }
            },
            ControlS2C::PlayerAppearanceUpdated {
                player_id,
                appearance,
            } if self.epoch.is_some() => {
                self.avatars.select(player_id, appearance);
            },
            ControlS2C::ContainerOpened { .. }
            | ControlS2C::ContainerUpdated { .. }
            | ControlS2C::ContainerClosed { .. } => {
                self.menu_event(world, control)?
            },
            ControlS2C::InventorySync { .. }
            // A receipt belongs to the admitted connection, independent of drop visibility.
            | ControlS2C::PickupReceipt { .. }
            | ControlS2C::DropSpawned { .. }
            | ControlS2C::DropUpdated { .. }
            | ControlS2C::DropDespawned { .. }
                if self.epoch.is_some() =>
            {
                self.possessions.control(world, control)?;
            },
            // Wildlife is meaningful only after Welcome. Dispatch once here so the
            // session boundary owns both the epoch guard and all reliable variants.
            ControlS2C::AnimalSpawned {
                server_tick,
                kind,
                pose,
                feed_cooldown,
            } if self.epoch.is_some() => {
                self.wildlife
                    .spawn(world, server_tick, kind, pose, feed_cooldown)?;
            },
            ControlS2C::AnimalDespawned { id } if self.epoch.is_some() => {
                self.wildlife.despawn(world, id);
            },
            ControlS2C::AnimalAte { id, started } if self.epoch.is_some() => {
                self.wildlife.ate(world, id, started);
            },
            ControlS2C::FeedResult {
                id,
                request_id,
                result,
            } if self.epoch.is_some() => {
                self.wildlife.result(world, id, request_id, result);
            },
            ControlS2C::BlockActionAck { cell, accepted } => {
                // Even a rejection consumes exactly one request on the reliable stream.
                if !accepted {
                    tracing::debug!(
                        "server rejected block action at {:?}",
                        cell
                    );
                }
                if let Some(edit) = self.block_receipts.receive(
                    cell.into(),
                    accepted,
                    std::time::Instant::now(),
                ) {
                    world.trigger(edit);
                }
            },
            ControlS2C::WeatherSync { server_tick, grid }
                if self.epoch.is_some() =>
            {
                if !grid.key.valid() {
                    tracing::warn!(
                        "ignoring invalid weather key {:?} at server tick {}",
                        grid.key,
                        server_tick.0
                    );
                } else if world
                    .get_resource::<Forecast>()
                    .is_none_or(|old| old.issued < server_tick.0)
                {
                    world.insert_resource(Forecast {
                        issued: server_tick.0,
                        grid,
                    });
                }
            },
            ControlS2C::DayTimeSync { ticks, advance } => {
                let next = DayTime { ticks, advance };
                // Preserve Bevy change ticks for repeated authoritative samples.
                if let Some(mut day) = world.get_resource_mut::<DayTime>() {
                    day.set_if_neq(next);
                } else {
                    world.insert_resource(next);
                }
            },
            // Wire bounds alone cannot validate material and lamp IDs against the negotiated pack.
            ControlS2C::Landmark { epoch, pos, cells }
                if self.epoch == Some(epoch) =>
            {
                let key = voxel_chunk::ChunkPos(pos.into());
                let blocks = &world.resource::<voxel_assets::Blocks>().0;
                // Both local and QUIC controls passed wire validation before this point.
                if !voxel_chunk::LandmarkCell::valid_for(blocks, &cells) {
                    return Err("invalid landmark snapshot".into());
                }
                world
                    .resource_mut::<voxel_world::Landmarks>()
                    .replace(key, cells);
            },
            ControlS2C::OpenColumn {
                epoch,
                key,
                subscription,
            } if self.epoch == Some(epoch) => {
                self.open_column(world, key, subscription)?;
            },
            // Remove whole columns and cancel both decoding and queued installation.
            ControlS2C::UnloadColumns { epoch, keys }
                if self.epoch == Some(epoch) =>
            {
                self.terrain.unload(world, keys);
            },
            _ => {},
        }
        Ok(())
    }

    /// Releases the connection, remote entities and joined simulation thread exactly once.
    pub(super) fn close(world: &mut World) {
        if let Some(mut session) = world.remove_resource::<Self>() {
            let reason = "left world".to_owned();
            let _ = session.client.send_control(ControlC2S::Disconnect {
                reason: reason.clone(),
            });
            session.client.disconnect(reason);
            if let Some(server) = session.integrated.take() {
                // The disconnected mirror can be torn down while the authoritative
                // world remains available for an explicit save retry at the title.
                super::PendingSave {
                    server,
                    quit: false,
                }
                .resolve(world, voxel_ui::SaveDecision::Retry);
            }
            voxel_avatar::AvatarLibrary::set_remote_catalog(world, None);
            session.clear_container(world);
            session.possessions.clear(world);
            // Close pending feeds and all mirrored hierarchies before replacing the session.
            session.wildlife.clear(world);
            for entity in session.players.into_values() {
                world.despawn(entity);
            }
        }
        // ChunkMap::leave owns terrain and landmark teardown, including a
        // cancelled or failed handshake that already received Welcome.
        // Drop map jobs and history here too, even if the HUD was never spawned.
        if let Some(mut map) =
            world.get_resource_mut::<voxel_player::ExploredMap>()
        {
            map.clear();
        }
        world.remove_resource::<Forecast>();
        world.remove_resource::<RemoteWorld>();
        world.remove_resource::<RemoteSpawn>();
        world.remove_resource::<LanHostStatus>();
        world.resource_mut::<MultiplayerMenu>().connecting = false;
    }
}
