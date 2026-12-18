//! End-to-end coverage of client ECS mirrors with real local and QUIC transports.

mod acceptance;
mod impairment;
#[path = "../../../voxel-server/tests/common/mod.rs"]
mod models;
mod replication;

use bevy::{
    prelude::*, state::app::StatesPlugin, text::EditableText,
    ui_widgets::Activate,
};
use std::{
    net::{SocketAddr, UdpSocket},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use voxel_assets::{ContentRules, Translations};

use voxel_core::GameState;
use voxel_game::{ClientNetPlugin, net::NetSession};
use voxel_net::QuicServer;
use voxel_player::{
    LocalIdentity, LocalPlayer, Look, MoveIntent, PhysicsPos, Player,
    PlayerIdentity,
};
use voxel_server::{ServerConfig, ServerHandle, ServerTransport};
use voxel_ui::{
    GameSettings, JoinRequest, LanHostStatus, LocalizedText, SettingsPanel,
    TitlePlugin,
};
use voxel_world::{
    ChunkMap, GenTask, RemoteWorld, SaveRoot, StreamingConfig,
    VoxelWorldPlugin, WorldSave,
};

struct Client {
    app: App,
    dir: PathBuf,
}

impl Client {
    /// Loads the same pack as the game without creating a renderer, camera or window.
    fn new() -> Self {
        Self::configured(|_| {})
    }

    /// Installs optional headless gameplay systems before the network plugin selects its spawner.
    fn configured(configure: impl FnOnce(&mut App)) -> Self {
        let dir = std::env::temp_dir()
            .join(format!("voxel-m14-{:032x}", fastrand::u128(..)));
        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            StatesPlugin,
            VoxelWorldPlugin,
            ClientNetPlugin,
            TitlePlugin,
        ))
        .init_resource::<GameSettings>()
        .init_resource::<Translations>()
        .insert_resource(SaveRoot(dir.clone()))
        .insert_resource(StreamingConfig::builder().radius(1).build());
        configure(&mut app);
        Self::rules().insert(app.world_mut());
        app.world_mut()
            .resource_mut::<NextState<GameState>>()
            .set(GameState::Title);
        app.finish();
        app.cleanup();
        app.update();
        Self { app, dir }
    }

    /// Activates a real title-screen action by its localized caption.
    fn press(&mut self, key: &str) {
        let world = self.app.world_mut();
        let button = world
            .query::<(&LocalizedText, &ChildOf)>()
            .iter(world)
            .find_map(|(label, parent)| {
                (label.0 == key).then(|| parent.parent())
            })
            .expect("title button");
        world.trigger(Activate { entity: button });
        self.app.update();
    }

    /// Pump the menu until cancellation has released the save for another action.
    fn cancel_world(&mut self) {
        self.press("title.cancel");
        let deadline = Instant::now() + Duration::from_secs(5);
        while self
            .app
            .world()
            .contains_resource::<voxel_ui::ConnectionStatus>()
        {
            assert!(Instant::now() < deadline, "launch did not cancel");
            std::thread::yield_now();
            self.app.update();
        }
        assert!(!self.app.world().contains_resource::<NetSession>());
        assert!(
            !self
                .app
                .world()
                .resource::<voxel_ui::MultiplayerMenu>()
                .connecting
        );
    }

    /// Fills the multiplayer form using the endpoint returned by the integrated host.
    fn join(&mut self, addr: SocketAddr) {
        self.press("title.multiplayer");
        let world = self.app.world_mut();
        for mut field in world.query::<&mut EditableText>().iter_mut(world) {
            if field.value() == "127.0.0.1:25565" {
                *field = EditableText::new(addr.to_string());
            }
        }
        self.press("title.connect");
    }

    /// Keep the real block registries and pin the test arena to a flat regional profile.
    fn rules() -> ContentRules {
        // Use a fixed regional elevation for repeatable transport tests.
        let mut rules = ContentRules::load_dir(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/content"),
        )
        .expect("load pack");
        rules.worldgen.0 =
            include_str!("../../../voxel-worldgen/tests/fixtures/flat.json")
                .into();
        rules
    }

    /// Pumps both apps until a replicated ECS condition is observable.
    #[track_caller]
    fn until(
        &mut self,
        other: &mut Self,
        mut condition: impl FnMut(&mut Self, &mut Self) -> bool,
    ) {
        let deadline = Instant::now() + Duration::from_secs(45);
        loop {
            self.app.update();
            other.app.update();
            if condition(self, other) {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for client replication"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Returns whether the current client has entered its mirrored world.
    fn playing(&self) -> bool {
        self.app.world().resource::<State<GameState>>().get()
            == &GameState::InGame
    }

    /// Drives the normal fixed-step publisher through its held input components.
    fn walk(&mut self, wish: Vec2, yaw: f32) {
        let world = self.app.world_mut();
        let (mut intent, mut look) = world
            .query_filtered::<(&mut MoveIntent, &mut Look), With<LocalPlayer>>()
            .single_mut(world)
            .expect("local player");
        intent.wish = wish;
        look.yaw = yaw;
        look.pitch = yaw / 2.;
    }

    /// Reads the latest predicted feet at a simulation boundary.
    fn feet(&mut self) -> Vec3 {
        let world = self.app.world_mut();
        world
            .query_filtered::<&PhysicsPos, With<LocalPlayer>>()
            .single(world)
            .expect("local player")
            .curr
    }

    /// Checks the interpolated entity against the settled authoritative position.
    fn sees(&mut self, other: &mut Self, yaw: f32) -> bool {
        let feet = other.feet();
        let id = &other.app.world().resource::<LocalIdentity>().0;
        let world = self.app.world_mut();
        world.query_filtered::<(&PlayerIdentity, &Transform, &Look), With<voxel_game::net::RemoteInterpolator>>()
            .iter(world).any(|(player, transform, look)| {
                player.0 == *id && transform.translation.distance(feet) < 0.1
                && (look.yaw - yaw).abs() < 0.001 && (look.pitch - yaw / 2.).abs() < 0.001
            })
    }

    /// Leaves through the same game state transition as the pause screen.
    fn leave(&mut self) {
        self.app
            .world_mut()
            .resource_mut::<NextState<GameState>>()
            .set(GameState::Title);
        self.app.update();
        assert!(!self.app.world().contains_resource::<NetSession>());
        assert!(!self.app.world().contains_resource::<RemoteWorld>());
        assert!(self.app.world().resource::<ChunkMap>().0.is_empty());
    }
}

impl Drop for Client {
    /// Removes this client's temporary profile and any test world.
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Two actual client worlds keep independent chunk maps and converge on both players' poses.
#[test]
fn moving_clients_converge_and_disconnect() {
    let mut a = Client::new();
    let mut b = Client::new();
    let listener =
        QuicServer::bind(([127, 0, 0, 1], 0).into()).expect("bind QUIC");
    let addr = listener.local_addr();
    let mut server = ServerHandle::spawn(
        ServerConfig::builder()
            .world_name("Distant".into())
            .seed(4)
            .view_radius(1)
            .build(),
        Client::rules(),
        ServerTransport::Dedicated(listener),
    )
    .expect("launch server");
    for client in [&mut a, &mut b] {
        client.app.insert_resource(JoinRequest(addr));
    }
    a.until(&mut b, |a, b| a.playing() && b.playing());
    let start = a.feet();
    a.walk(Vec2::X, 0.5);
    b.walk(-Vec2::X, 1.);
    // The positive strafe meets a wall after 0.2 blocks on this seed.
    a.until(&mut b, |a, b| {
        a.feet().xz().distance(start.xz()) > 0.15
            && b.feet().xz().distance(start.xz()) > 0.5
    });
    a.walk(Vec2::ZERO, 0.5);
    b.walk(Vec2::ZERO, 1.);
    a.until(&mut b, |a, b| a.sees(b, 1.) && b.sees(a, 0.5));
    b.leave();
    a.until(&mut b, |a, _| {
        let world = a.app.world_mut();
        world
            .query_filtered::<Entity, (With<Player>, Without<LocalPlayer>)>()
            .iter(world)
            .next()
            .is_none()
    });
    // The owner must see a successful final acknowledgement, not just a joined thread.
    server.shutdown().expect("successful server shutdown");
    a.until(&mut b, |a, _| !a.playing());
    assert!(!a.app.world().contains_resource::<NetSession>());
}

/// A saved world moves to the background server, accepts a LAN guest and releases its listener.
#[test]
fn integrated_world_opens_and_closes_lan() {
    let mut host = Client::new();
    let mut guest = Client::new();
    host.press("title.new");
    host.press("title.create");
    host.until(&mut guest, |host, _| {
        host.playing() && !host.app.world().resource::<ChunkMap>().0.is_empty()
    });
    let world = host.app.world_mut();
    // A spawn on the column edge needs the next visible column in each cardinal direction too.
    let center = voxel_chunk::ChunkPos::from_world(
        world
            .resource::<voxel_world::RemoteSpawn>()
            .0
            .floor()
            .as_ivec3(),
    )
    .0;
    assert!(
        voxel_world::ChunkPlanner::area(center, 2.5)
            .all(|pos| world.resource::<ChunkMap>().0.contains_key(&pos))
    );
    assert!(
        world.contains_resource::<RemoteWorld>()
            && !world.contains_resource::<WorldSave>()
    );
    assert!(world.query::<&GenTask>().iter(world).next().is_none());
    SettingsPanel::spawn(&mut world.commands(), true);
    world.flush();
    host.press("settings.open_lan");
    let world = host.app.world();
    let port = world
        .resource::<LanHostStatus>()
        .addr
        .expect("bound listener")
        .port();
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    guest.join(addr);
    host.until(&mut guest, |_, guest| {
        guest.playing()
            && !guest.app.world().resource::<ChunkMap>().0.is_empty()
    });
    host.leave();
    host.until(&mut guest, |_, guest| !guest.playing());
    // Quinn keeps the endpoint alive briefly to deliver close acknowledgments.
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match UdpSocket::bind(addr) {
            Ok(_) => break,
            Err(error)
                if error.kind() == std::io::ErrorKind::AddrInUse
                    && Instant::now() < deadline =>
            {
                std::thread::sleep(Duration::from_millis(10))
            },
            result => {
                result.expect("server released its socket");
            },
        }
    }
}

/// A slow peer must expose a cancel action and leave the saved-world buttons usable afterward.
#[test]
fn pending_join_can_be_cancelled_without_accepting_a_late_session() {
    let mut client = Client::new();
    let listener =
        QuicServer::bind(([127, 0, 0, 1], 0).into()).expect("loopback");
    // Keep the transport open without sending the application Welcome.
    client.join(listener.local_addr());
    client.app.update();
    assert!(
        client
            .app
            .world()
            .resource::<voxel_ui::MultiplayerMenu>()
            .connecting
    );
    client.press("title.cancel");
    client.app.update();
    assert!(
        !client
            .app
            .world()
            .resource::<voxel_ui::MultiplayerMenu>()
            .connecting
    );
    assert!(!client.app.world().contains_resource::<NetSession>());
    client.press("title.back");
    client.press("title.new");
    client.press("title.cancel");
    client.press("title.multiplayer");
    client.press("title.back");
    client.press("title.quit");
    assert_eq!(client.app.should_exit(), Some(AppExit::Success));
}

/// Starting a save must immediately replace the idle form with an actionable loading view.
#[test]
fn starting_local_world_shows_cancel_and_quit() {
    let mut client = Client::new();
    client.press("title.new");
    client.press("title.create");
    let world = client.app.world_mut();
    let labels = world
        .query::<&LocalizedText>()
        .iter(world)
        .map(|t| t.0)
        .collect::<Vec<_>>();
    assert!(labels.contains(&"title.preparing"), "{labels:?}");
    assert!(labels.contains(&"title.cancel") && labels.contains(&"title.quit"));
    // The server config retains this handle until it releases the save on exit.
    let voxel_ui::ConnectionStatus::World { preparation, .. } =
        world.resource::<voxel_ui::ConnectionStatus>()
    else {
        panic!("expected a local launch");
    };
    let startup = std::sync::Arc::downgrade(preparation);
    client.press("title.quit");
    assert_eq!(client.app.should_exit(), Some(AppExit::Success));
    assert!(startup.upgrade().is_none(), "pending server survived quit");
}

/// Backing out of deletion must leave the selected save intact, including after cancelling a launch.
#[test]
fn saved_world_actions_recover_after_cancelling_play() {
    let mut client = Client::new();
    client.press("title.new");
    client.press("title.create");
    client.cancel_world();
    let root = client.app.world().resource::<SaveRoot>();
    assert_eq!(root.worlds().len(), 1);
    client.press("title.delete");
    client.press("title.cancel");
    assert_eq!(client.app.world().resource::<SaveRoot>().worlds().len(), 1);
    client.press("title.play");
    // Delete as soon as the controls reappear, without a grace period for file I/O.
    client.cancel_world();
    client.press("title.delete");
    client.press("title.delete");
    assert!(
        client
            .app
            .world()
            .resource::<SaveRoot>()
            .worlds()
            .is_empty()
    );
}

/// Escape returns from a pending handshake and restores the same editable server address.
#[test]
fn escape_restores_the_pending_join_form() {
    let mut client = Client::configured(|app| {
        app.init_resource::<ButtonInput<KeyCode>>();
    });
    let listener =
        QuicServer::bind(([127, 0, 0, 1], 0).into()).expect("listener");
    let addr = listener.local_addr();
    client.join(addr);
    let address = addr.to_string();
    client
        .app
        .world_mut()
        .resource_mut::<ButtonInput<KeyCode>>()
        .press(KeyCode::Escape);
    client.app.update();
    let world = client.app.world_mut();
    assert!(!world.resource::<voxel_ui::MultiplayerMenu>().connecting);
    assert!(!world.contains_resource::<voxel_ui::ConnectionStatus>());
    assert!(
        world
            .query::<&EditableText>()
            .iter(world)
            .any(|field| field.value() == address.as_str())
    );
}

/// Both real clients actively fill missing terrain beyond the server's initial safety ring.
#[test]
fn integrated_and_quic_clients_request_distant_columns() {
    let mut host = Client::new();
    let mut guest = Client::new();
    for client in [&mut host, &mut guest] {
        // Exercise the production regional pack on both sides of the real transport.
        client.app.insert_resource(voxel_assets::WorldgenSettings(
            include_str!(
                "../../../../assets/content/data/horizon/worldgen/settings.json"
            )
            .into(),
        ));
        client.app.insert_resource(voxel_core::WorldSeed(20261128));
        client
            .app
            .world_mut()
            .resource_mut::<StreamingConfig>()
            .radius = 3;
    }
    host.press("title.new");
    host.press("title.create");
    host.until(&mut guest, |host, _| host.playing());
    let world = host.app.world_mut();
    SettingsPanel::spawn(&mut world.commands(), true);
    world.flush();
    host.press("settings.open_lan");
    let port = host
        .app
        .world()
        .resource::<LanHostStatus>()
        .addr
        .unwrap()
        .port();
    guest.join(([127, 0, 0, 1], port).into());
    host.until(&mut guest, |host, guest| {
        if !guest.playing() {
            return false;
        }
        let local = host.app.world();
        let remote = guest.app.world();
        let Some(spawn) = local.get_resource::<voxel_world::RemoteSpawn>()
        else {
            return false;
        };
        let center =
            voxel_chunk::ChunkPos::from_world(spawn.0.floor().as_ivec3()).0;
        // Overflow keeps advancing after capture. Wait for matching revisions
        // across both transports, then compare every cell and overlay below.
        let revision = |world: &World, pos| {
            let entity = *world.resource::<ChunkMap>().0.get(&pos)?;
            world.get::<voxel_world::ChunkRevision>(entity).copied()
        };
        voxel_world::ChunkPlanner::area(center, 4.5).all(|pos| {
            revision(local, pos)
                .is_some_and(|rev| revision(remote, pos) == Some(rev))
        })
    });
    // Only the authoritative server should run erosion. Shared and compressed
    // columns must decode to the same blocks and submerged sprites.
    let local = host.app.world();
    let remote = guest.app.world();
    for client in [local, remote] {
        assert_eq!(
            client
                .resource::<voxel_world::Generator>()
                .0
                .erosion_cache_stats()
                .builds,
            0
        );
    }
    // Both client transports must receive the same biome IDs without running terrain generation.
    let spawn = local.resource::<voxel_world::RemoteSpawn>().0;
    let center = voxel_chunk::ChunkPos::from_world(spawn.floor().as_ivec3()).0;
    let mut labels = std::collections::HashSet::new();
    for key in voxel_world::ChunkPlanner::columns(center, 4.5) {
        let tile = local
            .resource::<ChunkMap>()
            .0
            .biomes(key)
            .expect("integrated tile");
        let peer = remote
            .resource::<ChunkMap>()
            .0
            .biomes(key)
            .expect("QUIC tile");
        assert_eq!(tile, peer, "biome metadata differs at {key}");
        labels.extend(tile.cells);
    }
    assert!(
        labels.len() > 1,
        "expected distinct biomes in the regional view"
    );
    for (pos, entity) in &local.resource::<ChunkMap>().0 {
        let other = remote
            .resource::<ChunkMap>()
            .0
            .get(pos)
            .expect("same visible area");
        let a = &local.get::<voxel_world::ChunkData>(*entity).unwrap().0;
        let b = &remote.get::<voxel_world::ChunkData>(*other).unwrap().0;
        assert_eq!(a, b, "terrain mismatch at {pos:?}");
    }
    guest.leave();
    host.leave();
}

impl Client {
    /// Start a real host and obstruct the final atomic switch, leaving the old listing readable.
    fn obstruct_exit(&mut self) -> PathBuf {
        self.press("title.new");
        self.press("title.create");
        let deadline = Instant::now() + Duration::from_secs(15);
        while !self.playing() {
            assert!(Instant::now() < deadline, "host never entered the world");
            self.app.update();
            std::thread::yield_now();
        }
        let (dir, _) = self
            .app
            .world()
            .resource::<SaveRoot>()
            .worlds()
            .pop()
            .expect("created test world");
        std::fs::create_dir(dir.join("checkpoint.json.tmp"))
            .expect("obstruct final publication");
        dir
    }
}

/// A launcher without a primary window must never receive success for a failed integrated save.
#[test]
fn integrated_failed_exit_is_nonzero() {
    let mut host = Client::new();
    let dir = host.obstruct_exit();
    host.app.world_mut().write_message(AppExit::Success);
    host.app.update();
    assert_eq!(host.app.should_exit(), Some(AppExit::error()));
    assert!(!dir.join("checkpoint.json").exists());
}

/// Failed save-and-quit retains the worker for a retry and blocks other actions on the same save.
#[test]
fn integrated_failed_exit_can_retry_at_the_title() {
    let mut host = Client::new();
    let dir = host.obstruct_exit();
    host.leave();
    host.app.update();
    let world = host.app.world_mut();
    let labels = world
        .query::<&LocalizedText>()
        .iter(world)
        .map(|label| label.0)
        .collect::<Vec<_>>();
    assert!(labels.contains(&"title.save_failed"), "{labels:?}");
    assert!(
        labels.contains(&"title.retry_save")
            && labels.contains(&"title.discard_save")
    );
    assert!(
        !labels.contains(&"title.delete") && !labels.contains(&"title.play")
    );
    assert!(!dir.join("checkpoint.json").exists());
    host.press("title.retry_save");
    assert!(!dir.join("checkpoint.json").exists());
    std::fs::remove_dir(dir.join("checkpoint.json.tmp")).unwrap();
    host.press("title.retry_save");
    assert!(dir.join("checkpoint.json").exists());
    host.press("title.play");
    host.cancel_world();
}

/// Exercise Bevy's close request and title controls without Winit, a surface or a native window.
#[test]
fn integrated_failed_exit_keeps_the_window_until_retry_or_discard() {
    use bevy::window::{
        ClosingWindow, PrimaryWindow, WindowCloseRequested, WindowPlugin,
    };
    use voxel_ui::UnsavedProgress;

    for (retry, locale, language) in [
        (
            true,
            "zh_cn",
            include_str!(
                "../../../../assets/content/assets/horizon/lang/zh_cn.json"
            ),
        ),
        (
            false,
            "en_us",
            include_str!(
                "../../../../assets/content/assets/horizon/lang/en_us.json"
            ),
        ),
    ] {
        let mut host = Client::configured(|app| {
            // Only the ECS window lifecycle is installed. No platform runner or renderer is used.
            app.add_plugins(WindowPlugin::default());
            app.world_mut().resource_mut::<GameSettings>().language =
                locale.into();
            app.world_mut().resource_mut::<Translations>().merge(
                &format!("horizon:{locale}").parse().unwrap(),
                serde_json::from_str(language).unwrap(),
            );
        });
        let dir = host.obstruct_exit();
        let obstruction = dir.join("checkpoint.json.tmp");
        std::fs::remove_dir(&obstruction).unwrap();
        host.leave();
        let manifest = dir.join("checkpoint.json");
        let before = std::fs::read(&manifest).unwrap();
        let checkpoint: serde_json::Value =
            serde_json::from_slice(&before).unwrap();
        let generation = checkpoint
            .get("generation")
            .and_then(serde_json::Value::as_u64)
            .unwrap();
        host.press("title.play");
        let deadline = Instant::now() + Duration::from_secs(15);
        while !host.playing() {
            assert!(
                Instant::now() < deadline,
                "did not reopen the published world"
            );
            host.app.update();
            std::thread::yield_now();
        }
        std::fs::create_dir(&obstruction).unwrap();
        let world = host.app.world_mut();
        let window = world
            .query_filtered::<Entity, With<PrimaryWindow>>()
            .single(world)
            .unwrap();
        // Repeated close requests cannot bypass the confirmation or destroy the window.
        for _ in 0..2 {
            host.app
                .world_mut()
                .write_message(WindowCloseRequested { window });
            host.app.update();
            host.app.update();
            assert!(host.app.should_exit().is_none());
            let world = host.app.world_mut();
            assert!(world.get::<Window>(window).is_some());
            assert!(world.get::<ClosingWindow>(window).is_none());
            assert_eq!(
                world.resource::<UnsavedProgress>().last_generation,
                Some(generation)
            );
            assert!(
                world
                    .query::<&Text>()
                    .iter(world)
                    .any(|text| text.0.contains(&format!("g{generation}")))
            );
            assert_eq!(std::fs::read(&manifest).unwrap(), before);
        }
        // Even with storage healthy again, discard must not make an implicit second attempt.
        std::fs::remove_dir(&obstruction).unwrap();
        if retry {
            host.press("title.retry_save");
            assert_ne!(std::fs::read(&manifest).unwrap(), before);
            assert_eq!(host.app.should_exit(), Some(AppExit::Success));
        } else {
            host.press("title.discard_save");
            assert_eq!(std::fs::read(&manifest).unwrap(), before);
            assert_eq!(host.app.should_exit(), Some(AppExit::error()));
        }
        assert!(!host.app.world().contains_resource::<UnsavedProgress>());
    }
}
