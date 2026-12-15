//! Server admission, the world-entry barrier and authoritative player lifetimes.

use super::{NetSession, RemoteInterpolator};
use bevy::prelude::*;
use voxel_assets::{Blocks, WorldgenSettings};
use voxel_avatar::AvatarAppearance;
use voxel_core::{DayTime, GameState, WorldSeed};
use voxel_player::{
    LocalIdentity, LocalPlayer, Look, PhysicsPos, Player, PlayerIdentity,
};
use voxel_protocol::*;
use voxel_ui::{ConnectionStatus, LanHostStatus, MultiplayerMenu};
use voxel_world::{ChunkMap, Forecast, Generator, RemoteSpawn, RemoteWorld};

impl NetSession {
    /// Establish world identity before releasing early terrain and peers.
    pub(super) fn membership(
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
                world.remove_resource::<Forecast>();
                // The world plugin initializes an empty landmark index. ChunkMap::leave
                // resets it with its workers before any later session can join.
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
                    self.terrain_frame(world, stream)?;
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
            _ => {},
        }
        Ok(())
    }

    /// Keep the cancellable loading panel until the renderer can build the first mesh.
    pub(super) fn enter_when_ready(&self, world: &mut World) {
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
        if let Err(error) = crate::net::identity::Profile::remember(world) {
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
    pub(super) fn snapshot(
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
    pub(in crate::net) fn spawn_local(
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
}
