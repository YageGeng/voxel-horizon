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

use voxel_game::{ClientNetPlugin, net::NetSession};
use voxel_net::QuicServer;
use voxel_player::{
    LocalIdentity, LocalPlayer, Look, MoveIntent, PhysicsPos, Player,
    PlayerIdentity,
};
use voxel_server::{ServerConfig, ServerHandle, ServerTransport};
use voxel_state::GameState;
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

    /// Resolves the shipped registries for both sides of the handshake.
    fn rules() -> ContentRules {
        ContentRules::load_dir(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/content"),
        )
        .expect("load pack")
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
    server.shutdown();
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
