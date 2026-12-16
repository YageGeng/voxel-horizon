//! Connection lifecycle, authenticated anchors and latest-pose replication.

use std::collections::{HashMap, VecDeque};

use crate::save::SavedServerPlayer;
use crate::{
    ServerConfig,
    chunks::ChunkReplicator,
    metrics::{ServerIo, ServerTickMetrics},
};
use crate::{ServerPlayer, actions::BlockActions};
use bevy::{ecs::system::SystemParam, prelude::*};
use typed_builder::TypedBuilder;
use voxel_core::{DayTime, PlayerId, WeatherKey};
use voxel_net::{ConnectionId, NetServer, ServerEvent};
use voxel_protocol::*;
use voxel_world::{ForecastStamp, WeatherSimulation, WorldSave};

// Keep the shared ECS context here so each operation borrows the same session state.
mod broadcast;
mod controls;
mod dispatch;
// Feeding shares reliable order with menus, block edits and hotbar changes.
mod feeding;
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
    /// None reserves a queued baseline. Only an accepted baseline enables datagrams and food.
    #[builder(default)]
    pub known_animals: HashMap<NetEntityId, Option<AnimalPose>>,
    #[builder(default)]
    last_feed: Option<(u64, NetEntityId, FeedOutcome)>,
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
    // Session polling owns both action handling and reliable queue retries.
    transport: ServerIo<'w>,
    metrics: ResMut<'w, ServerTickMetrics>,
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
    // Take occupancy and settle feeding in the same ordered control dispatch.
    animals: ResMut<'w, voxel_world::Animals>,
    diets: Res<'w, voxel_assets::AnimalFoods>,
    pending: Local<'s, Vec<ServerEvent>>,
    disconnected: Local<'s, bool>,
    day_clock: Local<'s, u64>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ServerTransport;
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

    /// A one-frame link must deliver each snapshot and its receipt in order, once.
    #[test]
    fn pickup_backpressure_preserves_pairs() {
        use voxel_net::ClientEvent;
        let (mut app, mut client) = joined(1);
        let world = app.world_mut();
        let mut sessions = world.resource_mut::<ServerSessions>();
        let peer = sessions.peers.get_mut(&ConnectionId(0)).unwrap();
        for count in 1..=4 {
            peer.controls.push_back(ControlS2C::InventorySync {
                hotbar: 0,
                slots: vec![(
                    0,
                    WireItemStack {
                        item: 1,
                        durability: None,
                        count,
                    },
                )],
                carried: None,
            });
            peer.controls.push_back(ControlS2C::PickupReceipt {
                server_tick: Tick(count.into()),
                entries: vec![PickupLine {
                    item: 1,
                    count: 1,
                    durability: None,
                }],
            });
        }
        let mut events = Vec::new();
        let flush = world.register_system(|mut ctx: SessionContext<'_, '_>| {
            ctx.flush_controls()
        });
        for _ in 0..24 {
            world.run_system(flush).unwrap();
            client.poll_events(&mut events);
        }
        let pairs: Vec<_> = events
            .into_iter()
            .filter_map(|event| match event {
                ClientEvent::Control(ControlS2C::InventorySync {
                    slots,
                    ..
                }) => slots
                    .first()
                    .map(|(_, line)| (false, u64::from(line.count))),
                ClientEvent::Control(ControlS2C::PickupReceipt {
                    server_tick,
                    ..
                }) => Some((true, server_tick.0)),
                _ => None,
            })
            .collect();
        assert_eq!(
            pairs,
            (1..=4)
                .flat_map(|n| [(false, n), (true, n)])
                .collect::<Vec<_>>()
        );
    }

    /// Time the complete 16-player, 256-stack resolution including deferred despawns.
    #[test]
    #[ignore = "release pickup load measurement"]
    fn pickup_arbitration_pressure() {
        use std::time::Instant;
        use voxel_inventory::{ItemStack, OFFHAND};
        use voxel_world::DroppedItem;
        let (mut app, _client) = joined(2048);
        let world = app.world_mut();
        let item = world
            .resource::<voxel_assets::Items>()
            .0
            .by_name(&"horizon:oak_log".parse().unwrap())
            .unwrap();
        let stack = ItemStack::new(item, item.max_stack_size());
        // Let the normal motion step expire the grace period outside all pickup radii.
        let pos = world.resource::<WorldIdentity>().spawn + Vec3::Y * 4.;
        let id = world
            .spawn(DroppedItem::mirrored(stack, pos, Vec3::ZERO).unwrap())
            .id();
        // Advance only simulation to keep streaming from replacing the fixture entity.
        for _ in 0..20 {
            world
                .resource_mut::<Time<Fixed>>()
                .advance_by(DayTime::TICK);
            world.run_schedule(FixedUpdate);
        }
        let mut ready = *world.get::<DroppedItem>(id).unwrap();
        assert!(ready.ready());
        ready.replication_id = None;
        world.despawn(id);
        world
            .run_system_once(|mut ctx: SessionContext<'_, '_>| {
                for n in 1..16 {
                    let conn = ConnectionId(n);
                    let digest = ctx.world.digest;
                    ctx.dispatch(vec![
                        ServerEvent::Connected(conn),
                        hello(conn, &format!("actor{n}"), digest),
                    ]);
                }
            })
            .unwrap();
        let resolve = world.register_system(crate::drops::DropPickup::resolve);
        let mut times = Vec::new();
        let mut peak = 0;
        // All peers contend for each stack. Exactly sixteen stacks fit in each inventory.
        let mut players = world.query::<&mut ServerPlayer>();
        for round in 0..550 {
            for mut p in players.iter_mut(world) {
                p.motion.position = pos;
                p.inventory =
                    (0..OFFHAND - 16).map(|slot| (slot, stack)).collect();
            }
            for peer in
                world.resource_mut::<ServerSessions>().peers.values_mut()
            {
                peer.controls.clear();
            }
            for _ in 0..256 {
                world.spawn(ready);
            }
            let start = Instant::now();
            world.run_system(resolve).unwrap();
            if round >= 50 {
                times.push(start.elapsed());
            }
            let sessions = world.resource::<ServerSessions>();
            assert_eq!(sessions.peers.len(), 16);
            for peer in sessions.peers.values() {
                peak = peak.max(peer.controls.len());
                assert!(
                    matches!(peer.controls.back(), Some(ControlS2C::PickupReceipt { entries, .. })
                    if matches!(entries.as_slice(), [line] if line.count == 16 * u16::from(stack.count)))
                );
            }
        }
        times.sort_unstable();
        eprintln!(
            "pickup 16 players / 256 stacks: samples={} p50={:?} p95={:?} p99={:?} max queued per peer={peak}",
            times.len(),
            times[249],
            times[474],
            times[494]
        );
        assert_eq!(peak, 2);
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
