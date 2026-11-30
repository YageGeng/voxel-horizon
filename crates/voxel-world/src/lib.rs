//! The streamed voxel world: chunk entities, background generation and
//! meshing, and block editing.

mod components;
mod config;
mod connections;
mod edit;
mod generate;
mod map;
mod mesh;
mod planner;
mod stats;
mod streaming;
mod task;
mod translucent;
mod unload;

use std::sync::Arc;

use bevy::prelude::*;
use voxel_assets::{Blocks, GameState, WorldgenSettings};
use voxel_block::BlockId;
use voxel_chunk::Chunk;
use voxel_worldgen::{TerrainGenerator, WorldgenIds};

pub use components::{
    ChunkCoord, ChunkData, ChunkEntity, Edited, GenTask, NeedsMesh, Retries,
    StreamingAnchor,
};
pub use config::StreamingConfig;
pub use edit::{EditError, ReadVoxels, VoxelReader, VoxelWorld, WorldView};
pub use map::{ChunkMap, EditedChunks, Generator, WorldFloor};
pub use mesh::{ChunkMeshes, MeshSeq, MeshTask, TranslucentQuads};
pub use planner::ChunkPlanner;
pub use stats::StreamingStats;
pub use task::TaskOutcome;
pub use translucent::SortTask;

/// Ordered phases of chunk streaming within `Update`.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, SystemSet)]
pub enum StreamingSet {
    /// Re-plan around the anchor and unload far chunks.
    Plan,
    /// Start generation and meshing tasks.
    Dispatch,
    /// Collect finished generation.
    Collect,
    /// Apply finished meshes.
    Apply,
}

/// Streams, generates and meshes chunks around [`StreamingAnchor`].
pub struct VoxelWorldPlugin;

impl Plugin for VoxelWorldPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<StreamingConfig>()
            .init_resource::<ChunkMap>()
            .init_resource::<EditedChunks>()
            .init_resource::<ChunkPlanner>()
            .init_resource::<StreamingStats>()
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
            .add_systems(OnEnter(GameState::InGame), Generator::create)
            .add_systems(
                Update,
                (
                    (ChunkPlanner::plan, ChunkMap::unload)
                        .chain()
                        .in_set(StreamingSet::Plan),
                    (GenTask::dispatch, MeshTask::dispatch)
                        .in_set(StreamingSet::Dispatch),
                    (
                        GenTask::collect,
                        connections::LoadedConnections::reconcile,
                        NeedsMesh::mark_new_chunks,
                    )
                        .chain()
                        .in_set(StreamingSet::Collect),
                    (
                        MeshTask::apply,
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

impl Generator {
    /// Builds the terrain generator from the loaded content.
    pub(crate) fn create(
        mut commands: Commands<'_, '_>,
        blocks: Res<'_, Blocks>,
        settings: Res<'_, WorldgenSettings>,
        config: Res<'_, StreamingConfig>,
        mut exit: MessageWriter<'_, AppExit>,
    ) {
        let worldgen = &settings.0;
        match WorldgenIds::resolve(&worldgen.blocks, &worldgen.ores, &blocks.0)
        {
            Ok(ids) => {
                // Any full occluder works as the floor; none means no culling.
                let floor = (0..blocks.0.state_count())
                    .filter_map(|i| u16::try_from(i).ok().map(BlockId))
                    .find(|id| blocks.0.state(*id).is_full_occluder())
                    .unwrap_or(BlockId::AIR);
                commands.insert_resource(WorldFloor(Arc::new(Chunk::Uniform(
                    floor,
                ))));
                let generator =
                    TerrainGenerator::new(Arc::clone(worldgen), ids);
                commands.insert_resource(Generator(Arc::new(generator)));
                // Timings start with the world, not with asset loading.
                commands.insert_resource(StreamingStats::default());
                tracing::info!(
                    "world created: seed {}, radius {} chunks",
                    worldgen.seed,
                    config.radius
                );
            }
            Err(err) => {
                tracing::error!("cannot create world: {}", err);
                exit.write(AppExit::error());
            }
        }
    }
}
