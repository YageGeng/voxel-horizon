//! Authoritative terrain and player replication for dedicated and integrated worlds.

mod actions;
mod chunks;
mod clock;
mod containers;
mod drops;
pub use drops::ReplicatedDrop;
// Expose fixed-step and update reports to headless operators.
pub mod metrics;
mod player;
mod runtime;
mod save;
mod sessions;
// Wildlife consumes authenticated snapshots only on the authoritative instance.
mod wildlife;
mod ysm;

use std::sync::Arc;

use bevy::{app::ScheduleRunnerPlugin, prelude::*, state::app::StatesPlugin};
use typed_builder::TypedBuilder;
use voxel_assets::{
    Blocks, ContentRules, GameplayHash, Items, WorldgenSettings,
};
use voxel_core::{DayTime, GameState, WorldSeed};
use voxel_net::{NetServer, QuicServer, ServerMux};
use voxel_world::{
    Generator, StreamingConfig, StreamingSet, VoxelWorldPlugin, WorldSave,
};

pub use player::ServerPlayer;
pub use runtime::{ServerHandle, ShutdownError};

/// Build the exact greeting fingerprint in one place for both endpoints.
/// Use the live settings since a world can override the pack after loading.
pub fn session_digest(
    blocks: &Blocks,
    items: &Items,
    gameplay: GameplayHash,
    settings: &WorldgenSettings,
) -> voxel_protocol::ContentDigest {
    // Identical settings can still generate different cells across revisions,
    // even for packs without ruins. Keep this independent of the wire format.
    let mut terrain =
        blake3::Hasher::new_derive_key("Voxel Horizon terrain rules v1");
    terrain.update(&voxel_world::TERRAIN_REVISION.to_le_bytes());
    terrain.update(&gameplay.for_world(settings));
    voxel_protocol::ContentDigest::from_registry(
        &blocks.0,
        items.0.iter().map(|item| item.name.to_string()),
    )
    .with_rules(*terrain.finalize().as_bytes())
}

/// Owns either a standalone listener or an integrated endpoint with optional LAN access.
#[derive(Resource)]
pub enum ServerTransport {
    /// Allows an application to supply its own transport or wrap an existing endpoint.
    Custom(Box<dyn NetServer>),
    Dedicated(QuicServer),
    Integrated(ServerMux),
}

impl ServerTransport {
    /// Inspect transport capabilities without reserving a send slot.
    fn endpoint(&self) -> &dyn NetServer {
        match self {
            Self::Custom(host) => host.as_ref(),
            Self::Dedicated(host) => host,
            Self::Integrated(host) => host,
        }
    }

    /// Routes game traffic independently of the way the world was launched.
    fn host(&mut self) -> &mut dyn NetServer {
        match self {
            Self::Custom(host) => host.as_mut(),
            Self::Dedicated(host) => host,
            Self::Integrated(host) => host,
        }
    }
}

/// Launch parameters for one simulation; an existing save supplies its own name and seed.
#[derive(Resource, TypedBuilder)]
pub struct ServerConfig {
    pub world_name: String,
    pub seed: i32,
    pub view_radius: u8,
    #[builder(default = 16)]
    pub max_players: usize,
    #[builder(default = 1)]
    pub unload_margin: u8,
    #[builder(default)]
    pub save: Option<WorldSave>,
    /// Operator-installed model archives advertised by this world.
    #[builder(default)]
    pub models_dir: Option<std::path::PathBuf>,
    /// Allow the launcher to cancel before the simulation thread takes ownership of a save.
    #[builder(default)]
    pub preparation: Arc<voxel_world::WorldPreparation>,
}

/// Errors encountered before the simulation is ready for clients.
#[derive(Debug, thiserror::Error)]
pub enum ServerError {
    #[error(transparent)]
    Content(#[from] voxel_assets::ContentError),
    #[error("could not compile world generator: {0}")]
    Generator(String),
    #[error(transparent)]
    Thread(#[from] std::io::Error),
    #[error(transparent)]
    Save(#[from] voxel_world::SaveError),
    #[error("server stopped during startup")]
    Stopped,
}

impl ServerConfig {
    /// Builds a fully configured app on its owning thread from an already assembled pack.
    pub fn into_app(
        mut self,
        rules: ContentRules,
        transport: ServerTransport,
    ) -> Result<App, ServerError> {
        // A queued launch can be cancelled before the server thread even starts.
        if self.preparation.cancelled() {
            return Err(ServerError::Stopped);
        }
        let mut app = App::new();
        // Both launch paths share this runner and the exact same fixed simulation step.
        app.add_plugins((
            MinimalPlugins.set(ScheduleRunnerPlugin::run_loop(DayTime::TICK)),
            StatesPlugin,
            VoxelWorldPlugin,
            VoxelServerPlugin,
            clock::ServerClock::install,
        ));
        if let Some(mut save) = self.save.take() {
            // Never reinterpret a saved population as an empty or disabled content pack.
            save.check_animal_foods(&rules.animal_foods)?;
            // Isolate background chunk writes before the first simulation tick.
            save.enable_checkpoints()?;
            self.world_name.clone_from(&save.level().name);
            self.seed = save.level().seed;
            app.insert_resource(save);
        }
        let generator = Generator::from_settings(
            &rules.worldgen,
            &rules.blocks.0,
            Some(WorldSeed(self.seed)),
        )
        .map_err(|e| ServerError::Generator(e.to_string()))?;
        // Spawn placement samples just its local region when the server enters the world.
        if self.preparation.cancelled() {
            return Err(ServerError::Stopped);
        }
        app.insert_resource(ysm::YsmCatalogStore::scan(
            self.models_dir.as_deref(),
        )?);
        rules.insert(app.world_mut());
        app.insert_resource(generator)
            .insert_resource(WorldSeed(self.seed))
            .insert_resource(
                StreamingConfig::builder()
                    .radius(i32::from(self.view_radius))
                    // Tall columns need enough slots to finish multiple neighboring
                    // stacks per fixed tick even on small dedicated task pools.
                    .max_in_flight(StreamingConfig::default().max_in_flight.max(3 * voxel_chunk::SkyScan::LAYERS))
                    .unload_margin(i32::from(self.unload_margin))
                    .build(),
            )
            .insert_resource(transport)
            .insert_resource(self)
            .init_resource::<DayTime>();
        app.world_mut()
            .resource_mut::<NextState<GameState>>()
            .set(GameState::InGame);
        Ok(app)
    }
}

/// Installs the authoritative transport phases around terrain generation.
pub struct VoxelServerPlugin;

impl Plugin for VoxelServerPlugin {
    /// Applies poses before interest planning and sends only reconciled chunk data.
    fn build(&self, app: &mut App) {
        // Report phases describe measured work and must not alter system ordering.
        metrics::ServerTickMetrics::install(app);
        // Read the acknowledgement after the world's deferred save observers have run.
        app.add_systems(
            Last,
            runtime::ServerRuntime::finish
                .after(bevy::app::OnAppExitSystems)
                .run_if(on_message::<AppExit>),
        );
        app.add_systems(
            Update,
            ysm::YsmCatalogStore::distribute
                .after(chunks::ChunkSyncContext::replicate)
                .run_if(resource_exists::<sessions::WorldIdentity>),
        )
        .init_resource::<sessions::ServerSessions>()
        .init_resource::<drops::NextNetEntityId>()
        .add_observer(save::ServerCheckpoint::publish)
        .add_observer(drops::NextNetEntityId::assign)
        .add_systems(
            FixedUpdate,
            drops::DropPickup::resolve
                .after(voxel_world::DropStep)
                .after(ServerPlayer::simulate)
                .run_if(resource_exists::<sessions::WorldIdentity>),
        )
        .add_systems(
            FixedUpdate,
            // Physics, inventory settlement and fluid edits must all precede animal decisions.
            wildlife::simulate
                .after(voxel_world::TerrainStep)
                .after(drops::DropPickup::resolve)
                .after(ServerPlayer::simulate)
                .run_if(resource_exists::<sessions::WorldIdentity>),
        )
        .add_systems(
            Update,
            drops::DropReplication::reconcile
                .after(voxel_world::DropSync)
                .after(sessions::SessionContext::poll)
                .run_if(resource_exists::<sessions::WorldIdentity>),
        )
        .add_systems(
            OnEnter(GameState::InGame),
            sessions::WorldIdentity::initialize,
        )
        .add_systems(
            Update,
            sessions::SessionContext::poll
                .before(StreamingSet::Plan)
                .run_if(resource_exists::<sessions::WorldIdentity>),
        )
        .add_systems(
            Update,
            chunks::ChunkSyncContext::replicate
                .after(StreamingSet::Collect)
                .after(sessions::SessionContext::poll)
                .run_if(resource_exists::<sessions::WorldIdentity>),
        )
        .add_systems(
            Update,
            // The feed authority accepts only lives with an ordered, installed baseline.
            wildlife::reconcile
                .after(chunks::ChunkSyncContext::replicate)
                .before(drops::DropReplication::reconcile)
                .run_if(resource_exists::<sessions::WorldIdentity>),
        )
        .add_systems(
            FixedUpdate,
            ServerPlayer::simulate
                .run_if(resource_exists::<sessions::WorldIdentity>),
        )
        .add_systems(
            FixedPostUpdate,
            sessions::SessionContext::tick_menus
                .run_if(resource_exists::<sessions::WorldIdentity>),
        )
        .add_systems(
            FixedPostUpdate,
            (
                sessions::ServerSessions::broadcast,
                drops::DropReplication::broadcast,
                // Pose updates share the fixed clock but never block reliable event settlement.
                wildlife::broadcast,
            )
                .run_if(resource_exists::<sessions::WorldIdentity>),
        );
    }
}
