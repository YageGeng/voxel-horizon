//! Headless terrain streaming, world editing, physics and persistence.

// Only the authority advances wildlife, but both endpoints share its selection bounds.
mod animals;
// Detached records cross checkpoint boundaries without exposing the live spatial index.
pub use animals::{
    Animal, AnimalKey, AnimalRecord, AnimalTerrain, AnimalVisitor, Animals,
    WildlifeStats,
};
mod biomes;
mod block_entity;
mod components;
mod config;
mod connections;
mod drops;
mod edit;
mod fluid;
mod furnace;
mod generate;
mod landmarks;
mod map;
mod planner;
// Local and replicated edits invalidate the same sampled mesh neighborhood.
mod remesh;
mod remote;
mod save;
// Spawn validation is shared by local play and the authoritative server.
mod spawn;
mod stats;
mod streaming;
mod task;
mod tick;
mod unload;
mod weather;
pub use weather::{Forecast, ForecastStamp, WeatherSimulation, WeatherZone};

use std::sync::Arc;

use bevy::prelude::*;
use voxel_assets::{Blocks, WorldgenSettings};
use voxel_block::BlockId;
use voxel_chunk::Chunk;
use voxel_core::GameState;

// Expose pending work to capture tools without allowing them to advance simulation.
pub use fluid::FluidTicks;

pub use block_entity::{
    BlockEntities, BlockEntityId, CHEST_SLOTS, Chests, Furnaces,
};
pub use components::{
    BlockShapesChanged, ChunkCoord, ChunkData, ChunkEdited, ChunkEntity,
    ChunkRevision, Edited, GenTask, NeedsMesh, Retries, StreamingAnchor,
    StreamingRadius,
};
pub use config::StreamingConfig;
pub use drops::{DropSimPlugin, DropStep, DropSync, DroppedItem};
pub use edit::{
    EditError, FluidContact, PickTarget, Placement, ReadVoxels, Selection,
    VoxelReader, VoxelWorld, WorldView,
};
pub use generate::Generator;
// Share the same bounded synchronization state with the renderer and each peer.
pub use landmarks::{
    Landmark, LandmarkCursor, LandmarkJobs, LandmarkWindow, Landmarks,
};
pub use map::{ChunkIndex, ChunkMap, EditedChunks, WorldFloor};
pub use planner::ChunkPlanner;
pub use remote::{RemoteChunks, RemoteSpawn, RemoteWorld};
pub use save::{
    CheckpointReady, CheckpointTiming, CheckpointWriteFailed, ExitCheckpoint,
    ItemNames, Level, SaveError, SaveRoot, SaveWorld, SavedComponents,
    SavedSlot, SavedStack, Unsaved, WorldEntities, WorldSave,
};
pub use stats::StreamingStats;
// Expose queue timing only to workers that opt into it.
pub use task::{QueuedOutcome, TaskOutcome};
// Terrain is native. Cancellation only coordinates the integrated server and UI.
pub use generate::WorldPreparation;
// Share terrain identity with both handshake endpoints and the rock palette with rendering.
pub use voxel_worldgen::{
    Canopy, DistantResolution, DistantRock, DistantTile, DistantTree, Rock,
    TERRAIN_REVISION, WaterBody, WorldgenConfig,
};

/// Wildlife must inspect the final water level and block geometry of this fixed tick.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, SystemSet)]
pub struct TerrainStep;

/// Ordered phases of chunk streaming within `Update`.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, SystemSet)]
pub enum StreamingSet {
    /// Plan the union of all anchors and unload far chunks.
    Plan,
    /// Collect finished generation and fill the free worker slots.
    Dispatch,
    /// Reconcile newly generated and restored chunk data.
    Collect,
    /// Apply client presentation updates when present.
    Apply,
}

/// Streams and simulates terrain and dropped items around [`StreamingAnchor`]s.
pub struct VoxelWorldPlugin;

impl Plugin for VoxelWorldPlugin {
    /// Installs terrain compilation, world lifecycle systems and chunk streaming.
    fn build(&self, app: &mut App) {
        voxel_core::DayTime::configure(app);
        app.init_resource::<voxel_core::DayTime>();
        if !app.is_plugin_added::<DropSimPlugin>() {
            app.add_plugins(DropSimPlugin);
        }
        // Content loading installs this state first in a full client.
        if !app.world().contains_resource::<State<GameState>>() {
            app.init_state::<GameState>();
        }
        app.add_message::<ChunkEdited>()
            .init_resource::<StreamingConfig>()
            .init_resource::<ChunkMap>()
            // The checkpoint observer owns the registry even before the first visitor arrives.
            .init_resource::<Animals>()
            .init_resource::<biomes::BiomeJobs>()
            .init_resource::<Chests>()
            .init_resource::<Furnaces>()
            .init_resource::<EditedChunks>()
            // Clients keep the same presentation index but never derive it from partial replicas.
            .init_resource::<Landmarks>()
            .init_resource::<landmarks::LandmarkJobs>()
            .init_resource::<FluidTicks>()
            .init_resource::<ChunkPlanner>()
            .init_resource::<StreamingStats>()
            .init_resource::<WeatherSimulation>()
            .add_observer(WorldSave::save)
            .add_observer(save::WorldEntities::save)
            .configure_sets(
                Update,
                (
                    StreamingSet::Plan,
                    StreamingSet::Dispatch,
                    StreamingSet::Collect,
                    StreamingSet::Apply,
                )
                    .chain()
                    .run_if(in_state(GameState::InGame))
                    .run_if(resource_exists::<Generator>),
            )
            .add_systems(
                OnExit(GameState::Loading),
                // Publish the generator before the title or world-entry systems read it.
                Generator::compile.run_if(
                    resource_exists::<WorldgenSettings>
                        .and_then(resource_exists::<Blocks>)
                        .and_then(not(resource_exists::<Generator>)),
                ),
            )
            .add_systems(
                OnEnter(GameState::InGame),
                (
                    WorldFloor::create,
                    (save::WorldEntities::restore, WorldSave::resume)
                        .run_if(not(resource_exists::<RemoteWorld>))
                        .run_if(resource_exists::<WorldSave>),
                )
                    .run_if(resource_exists::<Generator>),
            )
            .add_systems(
                OnExit(GameState::InGame),
                (
                    ChunkMap::leave,
                    WeatherSimulation::leave,
                    (Chests::clear, Furnaces::clear, FluidTicks::clear),
                )
                    .chain(),
            )
            .add_systems(
                FixedUpdate,
                // Only the authoritative world advances block simulation.
                (FluidTicks::flow, VoxelWorld::run_ticks)
                    .in_set(TerrainStep)
                    .run_if(not(resource_exists::<RemoteWorld>))
                    .run_if(in_state(GameState::InGame))
                    .run_if(resource_exists::<Generator>),
            )
            .add_systems(
                Update,
                // After unloading, so chunks leaving this frame start writing at once.
                (WorldSave::autosave, WorldSave::flush)
                    .chain()
                    .after(StreamingSet::Plan)
                    .run_if(in_state(GameState::InGame))
                    .run_if(not(resource_exists::<RemoteWorld>))
                    .run_if(resource_exists::<WorldSave>),
            )
            .add_systems(
                Last,
                // After the window plugin writes `AppExit`, which ends the app this frame.
                WorldSave::save_on_exit
                    .in_set(bevy::app::OnAppExitSystems)
                    .run_if(in_state(GameState::InGame))
                    .run_if(not(resource_exists::<RemoteWorld>))
                    .run_if(resource_exists::<WorldSave>),
            )
            .add_systems(
                Update,
                (
                    (ChunkPlanner::plan, ChunkMap::unload)
                        .chain()
                        .in_set(StreamingSet::Plan)
                        .run_if(not(resource_exists::<RemoteWorld>)),
                    // Retire wildlife before any new baseline can reference a departed column.
                    Animals::park_unloaded.in_set(StreamingSet::Collect)
                        .run_if(not(resource_exists::<RemoteWorld>)),
                    // Release completed slots before dispatch. Cached restorations from this
                    // dispatch still reconcile together with generated data in Collect.
                    (GenTask::collect, GenTask::dispatch)
                        .chain()
                        .in_set(StreamingSet::Dispatch)
                        .run_if(not(resource_exists::<RemoteWorld>)),
                    (
                        connections::LoadedConnections::reconcile,
                        NeedsMesh::mark_new_chunks,
                        biomes::BiomeJobs::publish,
                    )
                        .chain()
                        .in_set(StreamingSet::Collect)
                        .run_if(not(resource_exists::<RemoteWorld>)),
                    // Survey edits only after loaded connection changes have been published.
                    landmarks::LandmarkJobs::update
                        .in_set(StreamingSet::Collect)
                        .after(connections::LoadedConnections::reconcile)
                        .run_if(not(resource_exists::<RemoteWorld>))
                        .run_if(resource_exists::<Blocks>),
                    // Record the cost after generation and neighbor commands have been applied.
                    ChunkPlanner::finish
                        .in_set(StreamingSet::Apply)
                        .run_if(not(resource_exists::<RemoteWorld>)),
                    StreamingStats::log.in_set(StreamingSet::Apply),
                ),
            );
    }
}

impl WorldFloor {
    /// Initializes streaming for the loaded pack and chooses a solid boundary below the world.
    pub(crate) fn create(
        mut commands: Commands<'_, '_>,
        blocks: Res<'_, Blocks>,
        generator: Res<'_, Generator>,
        config: Res<'_, StreamingConfig>,
    ) {
        // Any full occluder works as the floor; an all-transparent pack uses air.
        let floor = (0..blocks.0.state_count())
            .filter_map(|i| u16::try_from(i).ok().map(BlockId))
            .find(|id| blocks.0.state(*id).is_full_occluder())
            .unwrap_or(BlockId::AIR);
        commands.insert_resource(Self(Arc::new(Chunk::Uniform(floor))));
        commands.insert_resource(StreamingStats::default());
        let worldgen = generator.config();
        tracing::info!(
            "world created: seed {}, radius {} chunks, sea level {:?}",
            worldgen.seed,
            config.radius,
            worldgen.sea_level
        );
    }
}
