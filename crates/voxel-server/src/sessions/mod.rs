//! Connection lifecycle, authenticated anchors and latest-pose replication.

use std::collections::{HashMap, VecDeque};

use crate::save::SavedServerPlayer;
use crate::{ServerConfig, ServerTransport, chunks::ChunkReplicator};
use crate::{ServerPlayer, actions::BlockActions};
use bevy::{ecs::system::SystemParam, prelude::*};
use typed_builder::TypedBuilder;
use voxel_core::{DayTime, PlayerId, WeatherKey};
use voxel_net::{ConnectionId, ServerEvent};
use voxel_protocol::*;
use voxel_world::{ForecastStamp, WeatherSimulation, WorldSave};

// Keep the shared ECS context here so each operation borrows the same session state.
mod broadcast;
mod controls;
mod dispatch;
mod lifecycle;

#[derive(Resource)]
pub(crate) struct WorldIdentity {
    pub digest: ContentDigest,
    pub spawn: Vec3,
}

#[derive(TypedBuilder)]
pub(crate) struct ClientSession {
    pub anchor: Entity,
    name: String,
    id: PlayerId,
    #[builder(default)]
    pub known_drops: HashMap<NetEntityId, voxel_inventory::ItemStack>,
    #[builder(default)]
    furnace_frame: Option<ControlS2C>,
    #[builder(default)]
    forecast: Option<ForecastStamp>,
    #[builder(default)]
    delivered_weather: Option<Tick>,
    // Commands can defer multiple anchors in one poll, each with a distinct save.
    initial_pose: lifecycle::JoinPose,
    appearance: PlayerAppearanceWire,
    action: RemoteActionState,
    #[builder(default)]
    pub(crate) transfers: VecDeque<(PackHash, usize)>,
    pub chunks: ChunkReplicator,
}

#[derive(Default)]
pub(crate) struct Peer {
    pub session: Option<ClientSession>,
    pub controls: VecDeque<ControlS2C>,
    // Give QUIC time to deliver the ordered rejection before closing the endpoint.
    rejected_at: Option<u64>,
}

#[derive(Resource, Default)]
pub(crate) struct ServerSessions {
    pub peers: HashMap<ConnectionId, Peer>,
    pub tick: u64,
    // Keep dirty records until publication succeeds, including empty inventories.
    pub(crate) offline: HashMap<PlayerId, SavedServerPlayer>,
}

#[derive(SystemParam, TypedBuilder)]
pub(crate) struct SessionContext<'w, 's> {
    commands: Commands<'w, 's>,
    sessions: ResMut<'w, ServerSessions>,
    transport: ResMut<'w, ServerTransport>,
    #[builder(default)]
    save: Option<Res<'w, WorldSave>>,
    catalog: Res<'w, crate::ysm::YsmCatalogStore>,
    config: Res<'w, ServerConfig>,
    world: Res<'w, WorldIdentity>,
    day: Res<'w, DayTime>,
    generator: Res<'w, voxel_world::Generator>,
    weather: ResMut<'w, WeatherSimulation>,
    players: Query<'w, 's, (&'static mut ServerPlayer, &'static mut Transform)>,
    recipes: Res<'w, voxel_assets::Recipes>,
    actions: BlockActions<'w, 's>,
    pending: Local<'s, Vec<ServerEvent>>,
    disconnected: Local<'s, bool>,
    day_clock: Local<'s, u64>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::ecs::system::RunSystemOnce;
    use voxel_assets::ContentRules;
    use voxel_net::{NetClient, ServerMux, local_pair};

    /// Finish the deferred spawn while retaining the initial handshake in the queue.
    pub(super) fn joined(capacity: usize) -> (App, impl NetClient) {
        let mut rules = ContentRules::load_dir(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../assets/content"),
        )
        .expect("pack");
        // Handshake ordering does not depend on generating a whole continent.
        rules.worldgen.0 =
            include_str!("../../../voxel-worldgen/tests/fixtures/flat.json")
                .into();
        let (server, client) = local_pair(capacity);
        let mut app = ServerConfig::builder()
            .world_name("test".into())
            .seed(1)
            .view_radius(1)
            .build()
            .into_app(
                rules,
                ServerTransport::Integrated(ServerMux::new(server)),
            )
            .expect("app");
        app.update();
        let online = ConnectionId(0);
        let digest = app.world().resource::<WorldIdentity>().digest;

        app.world_mut()
            .run_system_once(move |mut ctx: SessionContext<'_, '_>| {
                ctx.dispatch(vec![
                    ServerEvent::Connected(online),
                    hello(online, "online", digest),
                ]);
            })
            .expect("install online anchor");
        (app, client)
    }

    /// Use the server's loaded rules for both clients.
    fn hello(
        conn: ConnectionId,
        name: &str,
        digest: ContentDigest,
    ) -> ServerEvent {
        ServerEvent::Control {
            conn,
            message: ControlC2S::Hello {
                content_digest: digest,
                player_id: PlayerId::new(name).expect("id"),
                display_name: name.into(),
                view_radius: 1,
            },
        }
    }

    /// Two freshly restored players can have different poses before their
    /// entity commands are applied at the end of the same poll.
    #[test]
    fn simultaneous_joins_announce_each_players_own_pose() {
        let (mut app, _client) = joined(32);
        let first = ConnectionId(1);
        let second = ConnectionId(2);
        app.world_mut()
            .run_system_once(move |mut ctx: SessionContext<'_, '_>| {
                let digest = ctx.world.digest;
                let id = PlayerId::new("returning").unwrap();
                let mut player = ServerPlayer::new(id.clone(), Vec3::new(7., 8., 9.));
                player.yaw = 1.25;
                player.pitch = -0.25;
                let saved = SavedServerPlayer::capture(&player, &voxel_world::ItemNames(&ctx.actions.items.0));
                ctx.sessions.offline.insert(id.clone(), saved);
                ctx.dispatch(vec![
                    ServerEvent::Connected(first),
                    hello(first, "returning", digest),
                    ServerEvent::Connected(second),
                    hello(second, "other", digest),
                ]);
                let peer = &ctx.sessions.peers[&second];
                assert!(peer.controls.iter().any(|frame| matches!(
                    frame,
                    ControlS2C::PlayerJoined { player_id, position, yaw, pitch, .. }
                        if player_id == &id && Vec3::from_array(*position) == player.motion.position
                            && yaw.to_bits() == player.yaw.to_bits()
                            && pitch.to_bits() == player.pitch.to_bits()
                )));
            })
            .expect("announce simultaneous joins");
    }

    /// A joining peer retains its suffix while another online peer can leave in the same poll.
    #[test]
    fn deferred_anchor_only_blocks_its_own_events() {
        let (mut app, _client) = joined(8);
        let online = ConnectionId(0);
        let joining = ConnectionId(1);
        let digest = app.world().resource::<WorldIdentity>().digest;

        app.world_mut()
            .run_system_once(move |mut ctx: SessionContext<'_, '_>| {
                ctx.dispatch(vec![
                    ServerEvent::Connected(joining),
                    hello(joining, "joining", digest),
                    ServerEvent::Disconnected {
                        conn: joining,
                        reason: String::new(),
                    },
                    ServerEvent::Disconnected {
                        conn: online,
                        reason: String::new(),
                    },
                ]);
                assert!(!ctx.sessions.peers.contains_key(&online));
                assert!(matches!(
                    ctx.pending.as_slice(),
                    [ServerEvent::Disconnected { conn, .. }] if *conn == joining
                ));
            })
            .expect("dispatch interleaved events");
    }
}
