//! Client transport lifecycle and authoritative world replication.

mod identity;
mod interpolation;
mod prediction;
mod session;

pub use interpolation::RemoteInterpolator;
pub use prediction::PredictionBuffer;

use bevy::{
    prelude::*,
    tasks::{IoTaskPool, Task, futures::check_ready},
};
pub use session::NetSession;
use std::{net::SocketAddr, sync::Arc};
use voxel_assets::{
    Blocks, ContentRules, Hotbar, Items, KnappingRecipes, Recipes,
    WorldgenSettings,
};
use voxel_net::{QuicClient, ServerMux, local_pair};
use voxel_player::{LocalIdentity, LocalPlayer, PlayerSet, RemoteBlockAction};
use voxel_protocol::{ContentDigest, ControlC2S};
use voxel_server::{ServerConfig, ServerHandle, ServerTransport};
use voxel_state::GameState;
use voxel_ui::{
    HostRequest, JoinRequest, LanHostStatus, MultiplayerMenu, OpenToLanRequest,
};
use voxel_world::{RemoteWorld, StreamingConfig, StreamingSet};

/// Owns an in-progress connection without blocking the application's event loop.
#[derive(Resource)]
struct Connecting(Task<Result<NetSession, String>>);

/// Installs integrated and QUIC client sessions into a presentation app.
pub struct ClientNetPlugin;

impl Plugin for ClientNetPlugin {
    /// Uses the camera-capable player spawner whenever the app installed it.
    fn finish(&self, app: &mut App) {
        if !app.is_plugin_added::<voxel_player::VoxelPlayerPlugin>() {
            app.add_systems(
                OnEnter(GameState::InGame),
                NetSession::spawn_local
                    .run_if(resource_exists::<voxel_world::RemoteSpawn>),
            );
        }
    }

    /// Polls connections before presentation and shuts down the server on world exit.
    fn build(&self, app: &mut App) {
        app.register_required_components::<LocalPlayer, PredictionBuffer>()
            .add_message::<RemoteBlockAction>()
            .add_message::<voxel_player::RemoteContainerAction>()
            .add_message::<voxel_player::RemoteKnappingAction>()
            .init_resource::<voxel_player::InventoryMenu>()
            .add_observer(voxel_player::RemoteMenuScreen::apply)
            .init_resource::<MultiplayerMenu>()
            .add_systems(Startup, identity::Profile::initialize)
            .add_systems(
                Update,
                (
                    Self::begin.run_if(
                        resource_exists::<HostRequest>
                            .or_else(resource_exists::<JoinRequest>),
                    ),
                    Self::connected.run_if(resource_exists::<Connecting>),
                )
                    .chain()
                    .run_if(in_state(GameState::Title)),
            )
            .add_systems(
                Update,
                NetSession::poll
                    .after(Self::connected)
                    .before(StreamingSet::Plan)
                    .run_if(resource_exists::<NetSession>),
            )
            .add_systems(
                Update,
                NetSession::publish
                    .run_if(in_state(GameState::InGame))
                    .run_if(resource_exists::<NetSession>),
            )
            .add_systems(
                FixedUpdate,
                PredictionBuffer::predict
                    .in_set(PlayerSet::Physics)
                    .run_if(resource_exists::<RemoteWorld>),
            )
            .add_systems(
                Update,
                (PredictionBuffer::reconcile, RemoteInterpolator::update)
                    .after(NetSession::poll)
                    .before(PlayerSet::Camera)
                    .run_if(resource_exists::<RemoteWorld>)
                    .run_if(resource_exists::<NetSession>),
            )
            .add_systems(
                Update,
                NetSession::forward_actions
                    .after(NetSession::poll)
                    .after(PlayerSet::Interact)
                    .run_if(resource_exists::<NetSession>),
            )
            // Capture the final roulette and hand clocks after Update animation sampling.
            .add_systems(PostUpdate, NetSession::collect_avatar_actions
                .run_if(resource_exists::<RemoteWorld>)
                .run_if(resource_exists::<NetSession>))
            .add_systems(OnExit(GameState::InGame), NetSession::close)
            .add_observer(Self::open_lan);
    }
}

impl ClientNetPlugin {
    /// Starts one connection attempt using either the selected save or a direct address.
    fn begin(world: &mut World) {
        let host = world.remove_resource::<HostRequest>();
        let remote = world.remove_resource::<JoinRequest>();
        if (host.is_none() && remote.is_none())
            || world.contains_resource::<Connecting>()
            || world.contains_resource::<NetSession>()
        {
            return;
        }
        // Retry profile I/O on demand; a failed read must not silently use the standalone ID.
        if !world.contains_resource::<identity::Profile>() {
            identity::Profile::initialize(world);
            if !world.contains_resource::<identity::Profile>() {
                world.resource_mut::<MultiplayerMenu>().connecting = false;
                return;
            }
        }
        world.resource_mut::<MultiplayerMenu>().connecting = true;
        let radius =
            u8::try_from(world.resource::<StreamingConfig>().radius.max(0))
                .unwrap_or(u8::MAX);
        let task = if let Some(HostRequest(save)) = host {
            let config = ServerConfig::builder()
                .world_name(save.level().name.clone())
                .seed(save.level().seed)
                .view_radius(radius)
                // Integrated hosts distribute only archives installed by the host operator.
                .models_dir(world.get_resource::<voxel_avatar::AvatarLibrary>().and_then(|lib| lib.dir().map(std::path::Path::to_path_buf)))
                .save(Some(save))
                .build();
            let rules = ContentRules::builder()
                .blocks(Blocks(Arc::clone(&world.resource::<Blocks>().0)))
                .items(Items(Arc::clone(&world.resource::<Items>().0)))
                .worldgen(WorldgenSettings(Arc::clone(
                    &world.resource::<WorldgenSettings>().0,
                )))
                .recipes(world.resource::<Recipes>().clone())
                .knapping(world.resource::<KnappingRecipes>().clone())
                .hotbar(world.resource::<Hotbar>().clone())
                .build();
            IoTaskPool::get().spawn(async move {
                let (server, client) = local_pair(256);
                let handle = ServerHandle::spawn(
                    config,
                    rules,
                    ServerTransport::Integrated(ServerMux::new(server)),
                )
                .map_err(|e| e.to_string())?;
                Ok(NetSession::new(Box::new(client), Some(handle)))
            })
        } else if let Some(JoinRequest(addr)) = remote {
            IoTaskPool::get().spawn(async move {
                QuicClient::connect(addr)
                    .map(|client| NetSession::new(Box::new(client), None))
                    .map_err(|e| e.to_string())
            })
        } else {
            return;
        };
        world.insert_resource(Connecting(task));
    }

    /// Sends the content handshake once the transport is ready.
    fn connected(world: &mut World) {
        let Some(result) = world
            .get_resource_mut::<Connecting>()
            .and_then(|mut c| check_ready(&mut c.0))
        else {
            return;
        };
        world.remove_resource::<Connecting>();
        let result = result.and_then(|mut session| {
            let id = world
                .get_resource::<LocalIdentity>()
                .ok_or("missing local identity")?;
            let digest = ContentDigest::from_registry(
                &world.resource::<Blocks>().0,
                world
                    .resource::<Items>()
                    .0
                    .iter()
                    .map(|item| item.name.to_string()),
            );
            session
                .client
                .send_control(ControlC2S::Hello {
                    content_digest: digest,
                    player_id: id.0.clone(),
                    display_name: world
                        .resource::<MultiplayerMenu>()
                        .name
                        .clone(),
                    view_radius: u8::try_from(
                        world.resource::<StreamingConfig>().radius.max(0),
                    )
                    .unwrap_or(u8::MAX),
                })
                .map_err(|e| e.to_string())?;
            Ok(session)
        });
        match result {
            Ok(session) => {
                world.insert_resource(session);
            },
            Err(reason) => Self::failed(world, reason),
        }
    }

    /// Restores the title with the transport's diagnostic after any failed session.
    fn failed(world: &mut World, reason: String) {
        tracing::warn!("multiplayer session ended: {}", reason);
        let mut menu = world.resource_mut::<MultiplayerMenu>();
        menu.connecting = false;
        menu.notice = Some(reason);
        if world.resource::<State<GameState>>().get() != &GameState::InGame {
            // Welcome and a disconnect can arrive together before the state transition.
            if world.contains_resource::<RemoteWorld>() {
                voxel_world::ChunkMap::leave(world);
            }
            NetSession::close(world);
            // Preserve the current join form and cancel an uncommitted Welcome.
            world.insert_resource(NextState::<GameState>::Unchanged);
            return;
        }
        world
            .resource_mut::<NextState<GameState>>()
            .set(GameState::Title);
    }

    /// Opens the live integrated world to the LAN once and publishes the bound port.
    fn open_lan(
        _: On<'_, '_, OpenToLanRequest>,
        session: Option<ResMut<'_, NetSession>>,
        status: Option<ResMut<'_, LanHostStatus>>,
    ) {
        let (Some(mut session), Some(mut status)) = (session, status) else {
            return;
        };
        if status.addr.is_some() {
            return;
        }
        if let Some(handle) = &mut session.integrated {
            match handle.open_to_lan(SocketAddr::from(([0, 0, 0, 0], 0))) {
                Ok(addr) => {
                    status.addr = Some(addr);
                    status.error = None;
                    tracing::info!("integrated world listening on {}", addr);
                },
                Err(error) => {
                    tracing::warn!("could not open LAN listener: {}", error);
                    status.error = Some(error.to_string());
                },
            }
        }
    }
}
