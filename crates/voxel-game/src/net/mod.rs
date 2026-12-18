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
    Blocks, ContentRules, GameplayHash, Hotbar, Items, Recipes,
    WorldgenSettings,
};
use voxel_core::GameState;
use voxel_net::{QuicClient, ServerMux, local_pair};
use voxel_player::{LocalIdentity, LocalPlayer, PlayerSet, RemoteBlockAction};
use voxel_protocol::ControlC2S;
use voxel_server::{ServerConfig, ServerHandle, ServerTransport};
use voxel_ui::{
    CancelConnection, ConnectionStatus, HostRequest, JoinRequest,
    LanHostStatus, MultiplayerMenu, OpenToLanRequest, SaveDecision,
    UnsavedProgress,
};
use voxel_world::{RemoteWorld, StreamingConfig, StreamingSet};

/// Owns an in-progress connection without blocking the application's event loop.
#[derive(Resource)]
struct Connecting {
    task: Task<Result<NetSession, String>>,
    preparation: Option<Arc<voxel_world::WorldPreparation>>,
}

/// Keep the paused server independent of the disconnected client's terrain and UI.
#[derive(Resource)]
struct PendingSave {
    server: ServerHandle,
    quit: bool,
}

impl PendingSave {
    /// Retain the live owner on a failed retry. Only an explicit discard skips publication.
    fn resolve(mut self, world: &mut World, decision: SaveDecision) {
        match decision {
            SaveDecision::Retry => {
                if let Err(error) = self.server.shutdown() {
                    world.insert_resource(UnsavedProgress {
                        last_generation: error.last_generation,
                        reason: error.reason,
                    });
                    world.insert_resource(self);
                    return;
                }
            },
            SaveDecision::Discard => {
                tracing::warn!(
                    "discarding unsaved progress after a failed exit save"
                );
                drop(self.server);
            },
        }
        world.remove_resource::<UnsavedProgress>();
        if self.quit {
            // Discard acknowledges the loss but cannot turn a failed save into success.
            world.write_message(AppExit::from_code(u8::from(
                decision == SaveDecision::Discard,
            )));
        }
    }

    /// Consume one title-screen decision only while this client still owns the failed save.
    fn decide(world: &mut World) {
        if let Some(decision) = world.remove_resource::<SaveDecision>()
            && let Some(save) = world.remove_resource::<Self>()
        {
            save.resolve(world, decision);
        }
    }
}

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
            // A headless client also consumes private receipts without installing HUD assets.
            .add_message::<voxel_player::Pickup>()
            .add_message::<RemoteBlockAction>()
            .add_message::<voxel_player::RemoteContainerAction>()
            .init_resource::<voxel_player::InventoryMenu>()
            .add_observer(voxel_player::RemoteMenuScreen::apply)
            .init_resource::<MultiplayerMenu>()
            .add_systems(Startup, identity::Profile::initialize)
            .add_systems(
                Update,
                (
                    PendingSave::decide.run_if(resource_exists::<SaveDecision>),
                    // Cancellation must win against a connection becoming ready this frame.
                    Self::cancel.run_if(resource_exists::<CancelConnection>),
                    Self::begin.run_if(not(resource_exists::<PendingSave>)).run_if(
                        resource_exists::<HostRequest>
                            .or_else(resource_exists::<JoinRequest>),
                    ),
                    Self::connected
                        .run_if(resource_exists::<Connecting>)
                        .run_if(not(resource_exists::<CancelConnection>)),
                )
                    .chain()
                    .before(voxel_ui::TitleContent)
                    .run_if(in_state(GameState::Title)),
            )
            .add_systems(
                Update,
                NetSession::poll
                    .after(Self::connected)
                    // Keep the last progress frame until the following state transition.
                    .after(voxel_ui::TitleContent)
                    // The renderer samples the newest drop history once, after all packets.
                    .before(voxel_world::DropSync)
                    .before(StreamingSet::Plan)
                    .run_if(resource_exists::<NetSession>),
            )
            .add_systems(
                FixedPostUpdate,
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
                // Sample the same visible wildlife poses for rendering and this frame's click.
                (
                    PredictionBuffer::reconcile,
                    RemoteInterpolator::update,
                    NetSession::present_animals,
                )
                    .after(NetSession::poll)
                    .before(PlayerSet::Camera)
                    .run_if(resource_exists::<RemoteWorld>)
                    .run_if(resource_exists::<NetSession>),
            )
            .add_systems(
                Update,
                // A map never participates in terrain demand. Project only after this poll's
                // committed baselines, replayed edits and final player pose are available.
                NetSession::project_minimap
                    .after(NetSession::poll)
                    .after(PlayerSet::Camera)
                    .run_if(resource_exists::<NetSession>)
                    .run_if(resource_exists::<voxel_player::ExploredMap>)
                    .run_if(in_state(GameState::InGame)),
            )
            .add_systems(
                Update,
                NetSession::forward_actions
                    .after(NetSession::poll)
                    .after(PlayerSet::Interact)
                    .run_if(resource_exists::<NetSession>),
            )
            // Demand is sent after gameplay controls, including while still on the loading screen.
            .add_systems(Update, NetSession::request_columns
                .after(NetSession::forward_actions)
                .run_if(resource_exists::<NetSession>)
                .run_if(resource_exists::<voxel_world::RemoteSpawn>))
            // Capture the final roulette and hand clocks after Update animation sampling.
            .add_systems(PostUpdate, NetSession::collect_avatar_actions
                .run_if(resource_exists::<RemoteWorld>)
                .run_if(resource_exists::<NetSession>))
            .add_systems(OnExit(GameState::InGame), NetSession::close)
            // Hold the primary window through the final synchronous attempt so a
            // failed close can still show the retry/discard dialog on the title screen.
            .add_systems(Last, Self::closing_window
                .after(bevy::window::close_when_requested)
                .before(bevy::window::ExitSystems))
            .add_systems(Last, Self::exit
                .in_set(bevy::app::OnAppExitSystems)
                .run_if(on_message::<AppExit>))
            .add_observer(Self::open_lan);
    }
}

impl ClientNetPlugin {
    /// Intercept only a local host's closing window, before Bevy despawns it next frame.
    fn closing_window(
        primary: Query<
            '_,
            '_,
            Entity,
            (
                With<bevy::window::PrimaryWindow>,
                With<bevy::window::ClosingWindow>,
            ),
        >,
        session: Option<Res<'_, NetSession>>,
        connecting: Option<Res<'_, Connecting>>,
        pending: Option<Res<'_, PendingSave>>,
        mut commands: Commands<'_, '_>,
        mut exits: MessageWriter<'_, AppExit>,
    ) {
        if let Ok(window) = primary.single()
            && (pending.is_some()
                || session.is_some_and(|s| s.integrated.is_some())
                || connecting.is_some_and(|c| c.preparation.is_some()))
        {
            commands
                .entity(window)
                .remove::<bevy::window::ClosingWindow>();
            exits.write(AppExit::Success);
        }
    }

    /// Defer a normal window exit for an actionable save failure. Never swallow a fatal exit.
    fn exit(world: &mut World) {
        Self::stop(world);
        if !world.contains_resource::<PendingSave>() {
            return;
        }
        let has_window = world
            .query_filtered::<&Window, With<bevy::window::PrimaryWindow>>()
            .iter(world)
            .next()
            .is_some();
        let mut exits = world.resource_mut::<Messages<AppExit>>();
        if !has_window || exits.get_cursor().read(&exits).any(AppExit::is_error)
        {
            exits.write(AppExit::error());
            return;
        }
        // Keep the window and frozen owner until the player chooses a recovery action.
        exits.clear();
        world.resource_mut::<PendingSave>().quit = true;
        world
            .resource_mut::<NextState<GameState>>()
            .set(GameState::Title);
    }

    /// Keep the save unavailable until its background owner has released it.
    fn cancel(world: &mut World) {
        if let Some(Connecting {
            task,
            preparation: Some(preparation),
        }) = world.get_resource::<Connecting>()
            && !task.is_finished()
        {
            // A synchronous launch can still be creating the checkpoint directory.
            // Poll across frames so deleting or reopening the save cannot race it.
            preparation.cancel();
            return;
        }
        Self::stop(world);
    }

    /// Stop pending startup and any established transport, including on window close or SIGINT.
    fn stop(world: &mut World) {
        let cancelled = world.remove_resource::<CancelConnection>().is_some();
        world.remove_resource::<HostRequest>();
        world.remove_resource::<JoinRequest>();
        if let Some(mut launch) = world.remove_resource::<Connecting>()
            && let Some(preparation) = launch.preparation.take()
        {
            // Only application exit can reach here with an unfinished local
            // launch. Signal cancellation before waiting for the last save owner.
            // A remote handshake is dropped without waiting for the peer.
            preparation.cancel();
            // A launch that won the cancellation race still owns an authoritative
            // server. Route its final result through the same close path as a live game.
            if let Ok(session) = bevy::tasks::block_on(&mut launch.task) {
                world.insert_resource(session);
            }
        }
        world.remove_resource::<ConnectionStatus>();
        if cancelled {
            tracing::info!("cancelled title-screen connection");
            world.insert_resource(NextState::<GameState>::Unchanged);
            // The server may already have sent terrain while the title was still visible.
            if world.contains_resource::<RemoteWorld>() {
                voxel_world::ChunkMap::leave(world);
            }
        }
        NetSession::close(world);
    }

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
        let mut preparation = None;
        let task = if let Some(HostRequest(save)) = host {
            let control = Arc::new(voxel_world::WorldPreparation::default());
            world.insert_resource(ConnectionStatus::World {
                name: save.level().name.clone(),
                seed: save.level().seed,
                preparation: Arc::clone(&control),
            });
            preparation = Some(Arc::clone(&control));
            let config = ServerConfig::builder()
                .world_name(save.level().name.clone())
                .seed(save.level().seed)
                .view_radius(radius)
                // Integrated hosts distribute only archives installed by the host operator.
                .models_dir(world.get_resource::<voxel_avatar::AvatarLibrary>().and_then(|lib| lib.dir().map(std::path::Path::to_path_buf)))
                .preparation(control)
                .save(Some(save))
                .build();
            let rules = ContentRules::builder()
                .gameplay(*world.resource::<GameplayHash>())
                .blocks(Blocks(Arc::clone(&world.resource::<Blocks>().0)))
                .items(Items(Arc::clone(&world.resource::<Items>().0)))
                .worldgen(WorldgenSettings(Arc::clone(
                    &world.resource::<WorldgenSettings>().0,
                )))
                .recipes(world.resource::<Recipes>().clone())
                // Pass the exact resolved diets through integrated startup.
                .animal_foods(world.resource::<voxel_assets::AnimalFoods>().clone())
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
            world.insert_resource(ConnectionStatus::Server(addr));
            IoTaskPool::get().spawn(async move {
                QuicClient::connect_async(addr)
                    .await
                    .map(|client| NetSession::new(Box::new(client), None))
                    .map_err(|e| e.to_string())
            })
        } else {
            return;
        };
        world.insert_resource(Connecting { task, preparation });
    }

    /// Sends the content handshake once the transport is ready.
    fn connected(world: &mut World) {
        let Some(result) = world
            .get_resource_mut::<Connecting>()
            .and_then(|mut c| check_ready(&mut c.task))
        else {
            return;
        };
        // A completed startup no longer owns any external resources.
        world.remove_resource::<Connecting>();
        let result = result.and_then(|mut session| {
            let id = world
                .get_resource::<LocalIdentity>()
                .ok_or("missing local identity")?;
            let digest = voxel_server::session_digest(
                world.resource::<Blocks>(),
                world.resource::<Items>(),
                *world.resource::<GameplayHash>(),
                world.resource::<WorldgenSettings>(),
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
        world.remove_resource::<ConnectionStatus>();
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
