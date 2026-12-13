//! Applies a single server connection to the client ECS world.

mod avatars;
mod containers;
mod outbound;
mod possessions;
mod terrain;

use super::RemoteInterpolator;
use bevy::prelude::*;
use std::collections::{HashMap, VecDeque};
use terrain::TerrainInbox;
use typed_builder::TypedBuilder;
use voxel_assets::{Blocks, WorldgenSettings};
use voxel_avatar::AvatarAppearance;
use voxel_net::{ClientEvent, NetClient};
use voxel_player::{
    LocalIdentity, LocalPlayer, Look, PhysicsPos, Player, PlayerIdentity,
};
use voxel_protocol::*;
use voxel_server::ServerHandle;
use voxel_state::{DayTime, GameState, WorldSeed};
use voxel_ui::{ConnectionStatus, LanHostStatus, MultiplayerMenu};
use voxel_world::{ChunkMap, Generator, RemoteSpawn, RemoteWorld};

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
    #[builder(default = Timer::new(std::time::Duration::from_millis(50), TimerMode::Repeating))]
    timer: Timer,
    #[builder(default)]
    last_tick: Option<Tick>,
    /// Independent bulk streams can arrive before the ordered Welcome.
    #[builder(default)]
    early: Vec<StreamS2C>,
    #[builder(default, setter(skip))]
    terrain: TerrainInbox,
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
                    self.terrain.receive(
                        world,
                        self.epoch,
                        stream,
                        &mut self.pending_controls,
                    )?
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
                ClientEvent::Disconnected(reason) => return Err(reason),
            }
        }
        // Resolve cache hits and publication errors before choosing the next transfer.
        self.avatars.poll_tasks(world)?;
        self.avatars
            .apply(world, &self.players, &mut self.pending_controls);
        self.possessions.apply_inventory(world);
        self.terrain.install_ready(world)?;
        if world.resource::<State<GameState>>().get() == &GameState::Title {
            self.enter_when_ready(world);
        }
        Ok(())
    }

    /// Keep the cancellable loading panel until the renderer can build the first mesh.
    fn enter_when_ready(&self, world: &mut World) {
        if self.epoch.is_none() {
            return;
        }
        // Embedded sessions can supply their own scene without a title-screen request.
        if let Some(ConnectionStatus::Receiving { view_radius, .. }) =
            world.get_resource::<ConnectionStatus>()
        {
            let progress = world
                .resource::<RemoteSpawn>()
                .terrain_percent(world.resource::<ChunkMap>(), *view_radius);
            if progress < 100 {
                if let ConnectionStatus::Receiving { percent, .. } =
                    &mut *world.resource_mut::<ConnectionStatus>()
                {
                    *percent = progress;
                }
                return;
            }
            world.remove_resource::<ConnectionStatus>();
        }
        world.resource_mut::<MultiplayerMenu>().connecting = false;
        if let Err(error) = super::identity::Profile::remember(world) {
            tracing::warn!("cannot save player name: {}", error);
        }
        world
            .resource_mut::<NextState<GameState>>()
            .set(GameState::InGame);
        tracing::info!(
            "joined multiplayer world with seed {}",
            world.resource::<WorldSeed>().0
        );
    }

    /// Sends each authoritative body to its local replay or remote playback timeline.
    fn snapshot(
        &mut self,
        world: &mut World,
        tick: Tick,
        players: Vec<PlayerSnapshot>,
    ) {
        // Large rosters span several datagrams at the same tick.
        if self.epoch.is_none()
            || self.last_tick.is_some_and(|last| last.0 > tick.0)
        {
            return;
        }
        self.last_tick = Some(tick);
        let now = world.resource::<Time<Real>>().elapsed_secs_f64();
        for pose in players {
            if pose.player_id == world.resource::<LocalIdentity>().0 {
                self.authority = Some(pose);
            } else if let Some(&entity) = self.players.get(&pose.player_id)
                && let Some(mut history) =
                    world.get_mut::<RemoteInterpolator>(entity)
            {
                history.push(now, pose);
            }
        }
    }

    /// Handles ordered roster, clock and world-entry updates.
    fn control(
        &mut self,
        world: &mut World,
        control: ControlS2C,
    ) -> Result<(), String> {
        match control {
            ControlS2C::Welcome {
                world_name,
                seed,
                view_radius,
                spawn,
                day_time,
                advance_time,
                server_tick,
                chunk_epoch,
                ..
            } if self.epoch.is_none() => {
                let generator = Generator::from_settings(
                    world.resource::<WorldgenSettings>(),
                    &world.resource::<Blocks>().0,
                    Some(WorldSeed(seed)),
                )
                .map_err(|e| e.to_string())?;
                world.insert_resource(generator);
                world.insert_resource(WorldSeed(seed));
                world.insert_resource(DayTime {
                    ticks: day_time,
                    advance: advance_time,
                });
                world.insert_resource(RemoteWorld);
                world.insert_resource(RemoteSpawn(Vec3::from_array(spawn)));
                if self.integrated.is_some() {
                    world.init_resource::<LanHostStatus>();
                }
                // Client demand cannot exceed the radius negotiated by the authoritative server.
                self.terrain.requests.radius = view_radius;
                self.epoch = Some(chunk_epoch);
                self.last_tick = Some(server_tick);
                for stream in std::mem::take(&mut self.early) {
                    self.terrain.receive(
                        world,
                        self.epoch,
                        stream,
                        &mut self.pending_controls,
                    )?;
                }
                // Welcome establishes the spawn coordinates before any chunks are guaranteed.
                if world.contains_resource::<ConnectionStatus>() {
                    world.insert_resource(ConnectionStatus::Receiving {
                        name: world_name,
                        seed,
                        view_radius,
                        percent: 0,
                    });
                }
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
            ControlS2C::KnappingSync {
                active,
                material,
                recipe,
                cells,
                remaining,
            } if self.epoch.is_some() => {
                use voxel_player::RemoteKnappingScreen;
                let screen = if active {
                    let material = material
                        .and_then(|id| {
                            world.resource::<voxel_assets::Items>().0.by_id(id)
                        })
                        .ok_or("invalid knapping material")?;
                    match recipe {
                        Some(index) => {
                            let recipe = world
                                .resource::<voxel_assets::KnappingRecipes>()
                                .0
                                .get(usize::from(index))
                                .ok_or("invalid knapping recipe")?;
                            if !recipe.ingredient.contains(material)
                                || cells & !recipe.pattern.waste() != 0
                                || recipe.pattern.remaining(cells)
                                    != u32::from(remaining)
                            {
                                return Err("invalid knapping flake".into());
                            }
                            RemoteKnappingScreen::Striking {
                                material,
                                recipe: index,
                                removed: cells,
                            }
                        },
                        None => RemoteKnappingScreen::Choosing(material),
                    }
                } else {
                    RemoteKnappingScreen::Close
                };
                world.trigger(screen);
            },
            ControlS2C::ContainerOpened {
                kind,
                cell,
                generation,
                slots,
                furnace,
            } if self.epoch.is_some() => {
                self.open_menu = Some((kind, cell.into(), generation));
                self.container(world, slots, furnace, true)?;
            },
            ControlS2C::ContainerUpdated {
                generation,
                slots,
                furnace,
            } if self.open_menu.is_some_and(|(_, _, g)| g == generation) => {
                self.container(world, slots, furnace, false)?
            },
            ControlS2C::ContainerClosed { generation }
                if self.open_menu.is_some_and(|(_, _, g)| g == generation) =>
            {
                self.clear_container(world);
            },
            ControlS2C::InventorySync {
                hotbar,
                slots,
                carried,
            } if self.epoch.is_some() => {
                self.possessions.inventory(world, hotbar, slots, carried)?
            },
            ControlS2C::DropSpawned {
                server_tick,
                id,
                stack,
                position,
                velocity,
            } if self.epoch.is_some() => self.possessions.spawn(
                world,
                server_tick,
                stack,
                voxel_protocol::DropPose::builder()
                    .id(id)
                    .position(position)
                    .velocity(velocity)
                    .build(),
            )?,
            ControlS2C::DropUpdated { id, stack } => {
                self.possessions.update(world, id, stack)?
            },
            ControlS2C::DropDespawned { id } => {
                self.possessions.remove(world, id)
            },
            ControlS2C::Reject { reason } => return Err(format!("{reason:?}")),
            ControlS2C::PlayerJoined {
                player_id,
                position,
                yaw,
                pitch,
                display_name,
            } if self.epoch.is_some()
                && player_id != world.resource::<LocalIdentity>().0 =>
            {
                self.players.entry(player_id.clone()).or_insert_with(|| {
                    world
                        .spawn((
                            Player,
                            PlayerIdentity(player_id),
                            Name::new(display_name),
                            Visibility::default(),
                            AvatarAppearance::default(),
                            RemoteInterpolator::default(),
                            Self::pose(position, yaw, pitch),
                        ))
                        .id()
                });
            },
            ControlS2C::PlayerLeft { player_id } => {
                self.avatars.forget(&player_id);
                if let Some(entity) = self.players.remove(&player_id) {
                    world.despawn(entity);
                }
            },
            ControlS2C::BlockActionAck {
                cell,
                accepted: false,
            } => {
                tracing::debug!("server rejected block action at {:?}", cell);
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
            ControlS2C::OpenColumn {
                epoch,
                key,
                subscription,
            } if self.epoch == Some(epoch) => {
                self.terrain.open(
                    world,
                    epoch,
                    key,
                    subscription,
                    &mut self.pending_controls,
                )?;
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

    /// Converts a server pose to consistent simulation and display components.
    fn pose(
        position: [f32; 3],
        yaw: f32,
        pitch: f32,
    ) -> (Transform, PhysicsPos, Look) {
        let curr = Vec3::from_array(position);
        (
            Transform::from_translation(curr),
            PhysicsPos { prev: curr, curr },
            Look { yaw, pitch },
        )
    }

    /// Provides a local player in clients that run the world without the camera/input plugin.
    pub(super) fn spawn_local(
        mut commands: Commands<'_, '_>,
        spawn: Res<'_, RemoteSpawn>,
        identity: Res<'_, LocalIdentity>,
    ) {
        commands.spawn((
            Player,
            LocalPlayer,
            PlayerIdentity(identity.0.clone()),
            Visibility::default(),
            DespawnOnExit(GameState::InGame),
            Self::pose(spawn.0.to_array(), 0., 0.),
        ));
    }

    /// Releases the connection, remote entities and joined simulation thread exactly once.
    pub(super) fn close(world: &mut World) {
        if let Some(mut session) = world.remove_resource::<Self>() {
            let reason = "left world".to_owned();
            let _ = session.client.send_control(ControlC2S::Disconnect {
                reason: reason.clone(),
            });
            session.client.disconnect(reason);
            if let Some(handle) = &mut session.integrated {
                handle.shutdown();
            }
            // The camera and pitch must be restored if the connection ends during a strike.
            if world
                .query_filtered::<&voxel_player::Knapping, With<LocalPlayer>>()
                .single(world)
                .is_ok_and(voxel_player::Knapping::is_active)
            {
                world.trigger(voxel_player::RemoteKnappingScreen::Close);
            }
            voxel_avatar::AvatarLibrary::set_remote_catalog(world, None);
            session.clear_container(world);
            session.possessions.clear(world);
            for entity in session.players.into_values() {
                world.despawn(entity);
            }
        }
        world.remove_resource::<RemoteWorld>();
        world.remove_resource::<RemoteSpawn>();
        world.remove_resource::<LanHostStatus>();
        world.resource_mut::<MultiplayerMenu>().connecting = false;
    }
}
