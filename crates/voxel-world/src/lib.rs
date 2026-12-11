//! The streamed voxel world: chunk entities, background generation and
//! meshing, and block editing.

mod block_entity;
mod components;
mod config;
mod connections;
mod drops;
mod edit;
mod eye;
mod fluid;
mod furnace;
mod generate;
mod light_volume;
mod lighting;
mod map;
mod mesh;
mod planner;
mod save;
mod sky;
mod stats;
mod streaming;
mod task;
mod tick;
mod translucent;
mod unload;
mod visibility;

use std::sync::Arc;

use bevy::prelude::*;
use voxel_assets::{Blocks, WorldgenSettings};
use voxel_block::BlockId;
use voxel_chunk::Chunk;
use voxel_state::GameState;

use fluid::FluidTicks;

pub use block_entity::{
    BlockEntities, BlockEntityId, CHEST_SLOTS, Chests, Furnaces,
};
pub use components::{
    ChunkCoord, ChunkData, ChunkEntity, Edited, GenTask, NeedsMesh, Retries,
    StreamingAnchor,
};
pub use config::StreamingConfig;
pub use drops::{
    DropStep, DroppedItem, DroppedItemPlugin, ItemModels, ItemPose,
    ItemRenderer, ItemVisual, LightFrom,
};
pub use edit::{
    EditError, FluidContact, ReadVoxels, VoxelReader, VoxelWorld, WorldView,
};
pub use generate::Generator;
pub use lighting::{ChunkIllumination, LightDemand};
pub use map::{ChunkMap, EditedChunks, WorldFloor};
pub use mesh::{ChunkMeshes, MeshSeq, MeshTask};
pub use planner::ChunkPlanner;
pub use save::{
    ItemNames, Level, SaveError, SaveRoot, SaveWorld, SavedComponents,
    SavedSlot, SavedStack, Unsaved, WorldSave,
};
pub use stats::{StreamingQueues, StreamingStats};
pub use task::TaskOutcome;
pub use translucent::{SortTask, TranslucentQuads};
pub use visibility::{
    FaceCulling, SectionCensus, SectionCulling, TerrainOrder,
};
pub use voxel_worldgen::{WaterBody, WorldgenConfig};

/// Ordered phases of chunk streaming within `Update`.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, SystemSet)]
pub enum StreamingSet {
    /// Re-plan around the anchor and unload far chunks.
    Plan,
    /// Collect finished generation and fill the free worker slots.
    Dispatch,
    /// Reconcile newly generated and restored chunk data.
    Collect,
    /// Apply finished meshes and dispatch ready replacements.
    Apply,
}

/// Streams, generates and meshes chunks around [`StreamingAnchor`].
pub struct VoxelWorldPlugin;

impl Plugin for VoxelWorldPlugin {
    /// Installs terrain compilation, world lifecycle systems and chunk streaming.
    fn build(&self, app: &mut App) {
        app.add_plugins(DroppedItemPlugin)
            .init_resource::<StreamingConfig>()
            .init_resource::<voxel_render::FogSettings>()
            .init_resource::<ChunkMap>()
            .init_resource::<Chests>()
            .init_resource::<Furnaces>()
            .init_resource::<sky::SkyColumns>()
            .init_resource::<EditedChunks>()
            .init_resource::<FluidTicks>()
            .init_resource::<ChunkPlanner>()
            .init_resource::<StreamingStats>()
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
                        .run_if(resource_exists::<WorldSave>),
                )
                    .run_if(resource_exists::<Generator>),
            )
            .add_systems(
                OnExit(GameState::InGame),
                (
                    ChunkMap::leave,
                    (Chests::clear, Furnaces::clear, FluidTicks::clear),
                )
                    .chain(),
            )
            .add_systems(
                FixedUpdate,
                (FluidTicks::flow, VoxelWorld::run_ticks)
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
                    .run_if(resource_exists::<WorldSave>),
            )
            .add_systems(
                Last,
                // After the window plugin writes `AppExit`, which ends the app this frame.
                WorldSave::save_on_exit
                    .in_set(bevy::app::OnAppExitSystems)
                    .run_if(in_state(GameState::InGame))
                    .run_if(resource_exists::<WorldSave>),
            )
            .add_systems(
                PostUpdate,
                VoxelReader::update_eye
                    .after(bevy::transform::TransformSystems::Propagate)
                    .before(voxel_render::RenderSet::Exposure)
                    .run_if(in_state(GameState::InGame)),
            )
            .add_systems(
                Update,
                (
                    (ChunkPlanner::plan, ChunkMap::unload)
                        .chain()
                        .in_set(StreamingSet::Plan),
                    ChunkPlanner::paint_biomes
                        .after(ChunkPlanner::plan)
                        .in_set(StreamingSet::Plan)
                        .run_if(resource_exists::<voxel_render::BiomeMap>),
                    StreamingConfig::publish_fog,
                    // Release completed slots before dispatch. Cached restorations from this
                    // dispatch still reconcile together with generated data in Collect.
                    (GenTask::collect, GenTask::dispatch)
                        .chain()
                        .in_set(StreamingSet::Dispatch),
                    (
                        connections::LoadedConnections::reconcile,
                        sky::SkyColumns::initialize,
                        NeedsMesh::mark_new_chunks,
                    )
                        .chain()
                        .in_set(StreamingSet::Collect),
                    ChunkMap::feed_light_volume
                        .after(StreamingSet::Apply)
                        .run_if(
                            resource_exists::<voxel_render::ColoredLightVolume>,
                        ),
                    (
                        MeshTask::apply,
                        MeshTask::dispatch,
                        StreamingStats::report_initial_load,
                        SortTask::start,
                        SortTask::apply,
                        StreamingStats::log,
                    )
                        .chain()
                        .in_set(StreamingSet::Apply),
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
