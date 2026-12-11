//! Terrain generation tasks: dispatch, collection and neighbour marking.

use std::sync::Arc;

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use bevy::tasks::futures::check_ready;
use voxel_assets::{Blocks, ContentFailure, WorldgenSettings};
use voxel_block::BlockRegistry;
use voxel_chunk::{Chunk, ChunkPos, LocalPos};
use voxel_state::WorldSeed;
use voxel_worldgen::{
    TerrainGenerator, TerrainSurface, WorldgenConfig, WorldgenError,
};

use crate::connections::GeneratedConnections;
use crate::streaming::Streaming;
use crate::task::TaskOutcome;
use crate::{
    ChunkCoord, ChunkData, ChunkEntity, ChunkMap, ChunkPlanner, Edited,
    GenTask, NeedsMesh, Retries, StreamingStats, Unsaved,
};

/// Terrain rules compiled against the loaded content pack's block registry.
#[derive(Clone, Resource)]
pub struct Generator(pub Arc<TerrainGenerator>);

impl Generator {
    /// Parses the pack's settings, optionally replacing its seed before compilation.
    ///
    /// # Errors
    /// Returns an error if the settings could not be parsed or compiled.
    pub fn from_settings(
        settings: &WorldgenSettings,
        blocks: &BlockRegistry,
        seed: Option<WorldSeed>,
    ) -> Result<Self, WorldgenError> {
        let mut config: WorldgenConfig = serde_json::from_str(&settings.0)
            .map_err(|error| WorldgenError::InvalidSettings {
                details: error.to_string(),
            })?;
        if let Some(seed) = seed {
            config.seed = seed.0;
        }
        Self::from_config(config, blocks)
    }

    /// Compiles resolved settings, such as a world saved with a different seed.
    ///
    /// # Errors
    /// Returns an error if the settings cannot be used with the given block registry.
    pub fn from_config(
        config: WorldgenConfig,
        blocks: &BlockRegistry,
    ) -> Result<Self, WorldgenError> {
        TerrainGenerator::new(config, blocks)
            .map(|terrain| Self(Arc::new(terrain)))
    }

    /// Returns the configuration used to compile the terrain.
    #[must_use]
    pub fn config(&self) -> &WorldgenConfig {
        self.0.config()
    }

    /// Generates the block data at the requested chunk position.
    #[must_use]
    pub fn generate(&self, pos: ChunkPos) -> Chunk {
        self.0.generate(pos)
    }

    /// Samples the ground and water columns at the given horizontal coordinates.
    #[must_use]
    pub fn surface_at(&self, x: i32, z: i32) -> TerrainSurface {
        self.0.surface_at(x, z)
    }

    /// Compiles the loaded settings on leaving the loading state.
    pub fn compile(
        mut commands: Commands<'_, '_>,
        settings: Res<'_, WorldgenSettings>,
        blocks: Res<'_, Blocks>,
        seed: Option<Res<'_, WorldSeed>>,
        mut exit: MessageWriter<'_, AppExit>,
    ) {
        let seed = seed.as_deref().copied();
        tracing::debug!(
            "compiling terrain with launch seed {:?}",
            seed.map(|seed| seed.0)
        );
        match Self::from_settings(&settings, &blocks.0, seed) {
            Ok(generator) => {
                tracing::info!(
                    "compiled terrain with seed {}",
                    generator.config().seed
                );
                commands.insert_resource(generator);
            },
            Err(error) => {
                tracing::error!(
                    "content loading failed while compiling terrain: {}",
                    error
                );
                commands.insert_resource(ContentFailure(error.to_string()));
                exit.write(AppExit::error());
            },
        }
    }
}

impl GenTask {
    /// Starts a generation task for `pos`.
    fn spawn(generator: &Generator, pos: ChunkPos) -> Self {
        let generator = Arc::clone(&generator.0);
        let span = tracing::debug_span!("generate", chunk = ?pos.0);
        Self(TaskOutcome::spawn(span, move || {
            generator.generate_with_connections(pos)
        }))
    }

    /// Starts generation for the nearest queued chunks while fewer than
    /// `max_in_flight` generations run.
    pub(crate) fn dispatch(
        mut commands: Commands<'_, '_>,
        mut streaming: Streaming<'_>,
        generator: Res<'_, Generator>,
        running: Query<'_, '_, (), With<GenTask>>,
    ) {
        streaming.spawn_queued(
            &mut commands,
            &generator,
            running.iter().count(),
        );
    }

    /// Hands finished generation results to [`GenResults::finish`].
    pub(crate) fn collect(
        mut tasks: Query<
            '_,
            '_,
            (Entity, &ChunkCoord, &mut GenTask, Option<&Retries>),
        >,
        mut results: GenResults<'_, '_>,
    ) {
        for (entity, coord, mut task, retries) in &mut tasks {
            if let Some(outcome) = check_ready(&mut task.0) {
                let retried = retries.map_or(0, |r| r.0);
                results.finish(entity, coord.0, retried, outcome);
            }
        }
    }
}

impl Streaming<'_> {
    /// Pops the nearest queued positions and spawns their chunk entities
    /// until `in_flight` generations run. Positions already loaded or no
    /// longer in range are skipped; edited chunks come back from
    /// `EditedChunks` and saved ones from disk without regenerating.
    fn spawn_queued(
        &mut self,
        commands: &mut Commands<'_, '_>,
        generator: &Generator,
        mut in_flight: usize,
    ) {
        let reach = ChunkPlanner::data_radius(self.config.radius);
        while in_flight < self.config.max_in_flight {
            let Some(std::cmp::Reverse((_, xyz))) = self.planner.queue.pop()
            else {
                break;
            };
            let pos = ChunkPos(IVec3::from_array(xyz));
            if self.map.0.contains_key(&pos)
                || !self.planner.within_any(pos, reach)
            {
                continue;
            }
            let at = Transform::from_translation(pos.origin().as_vec3());
            let mut entity = commands.spawn((ChunkEntity, ChunkCoord(pos), at));
            if let Some(data) = self.edited.0.remove(&pos) {
                // A cached chunk may still be on its way to disk.
                entity.insert((ChunkData(data), Edited, Unsaved));
            } else if let Some(save) =
                self.save.as_deref().filter(|save| save.has(pos))
            {
                // Saved data, like an edit, rechecks its borders against new neighbors.
                entity.insert((save.restore(generator, pos), Edited));
                in_flight += 1;
            } else {
                // Generated data has no saved copy yet.
                entity.insert((GenTask::spawn(generator, pos), Unsaved));
                in_flight += 1;
            }
            self.map.0.insert(pos, entity.id());
        }
        self.stats.queued = self.planner.queue.len();
    }
}

/// What finishing a generation task touches.
#[derive(SystemParam)]
pub(crate) struct GenResults<'w, 's> {
    commands: Commands<'w, 's>,
    map: ResMut<'w, ChunkMap>,
    stats: ResMut<'w, StreamingStats>,
    generator: Res<'w, Generator>,
}

impl GenResults<'_, '_> {
    /// Stores a generated chunk, or retries a panicked task once before
    /// dropping the chunk.
    fn finish(
        &mut self,
        entity: Entity,
        pos: ChunkPos,
        retried: u8,
        outcome: TaskOutcome<(Chunk, Vec<LocalPos>)>,
    ) {
        match outcome.value {
            Ok((chunk, connections)) => {
                self.stats.record_gen(outcome.elapsed);
                if outcome.elapsed > StreamingStats::SLOW_TASK {
                    tracing::warn!(
                        "chunk {:?} generation took {} ms",
                        pos.0,
                        outcome.elapsed.as_millis()
                    );
                }
                let mut ready = self.commands.entity(entity);
                ready.remove::<GenTask>().insert(ChunkData(Arc::new(chunk)));
                if !connections.is_empty() {
                    ready.insert(GeneratedConnections::from(connections));
                }
            },
            Err(message) if retried < 1 => {
                tracing::warn!(
                    "chunk {:?} generation panicked, retrying: {}",
                    pos.0,
                    message
                );
                let task = GenTask::spawn(&self.generator, pos);
                self.commands.entity(entity).insert((task, Retries(1)));
            },
            Err(message) => {
                tracing::warn!(
                    "chunk {:?} generation failed twice, skipping: {}",
                    pos.0,
                    message
                );
                self.commands.entity(entity).despawn();
                self.map.0.remove(&pos);
            },
        }
    }
}

impl NeedsMesh {
    /// Flags new chunks and their loaded neighbours for (re)meshing.
    pub(crate) fn mark_new_chunks(
        mut commands: Commands<'_, '_>,
        added: Query<'_, '_, (Entity, &ChunkCoord), Added<ChunkData>>,
        loaded: Query<'_, '_, (), With<ChunkData>>,
        map: Res<'_, ChunkMap>,
    ) {
        for (entity, coord) in &added {
            commands.entity(entity).insert(NeedsMesh);
            for (_, neighbor) in coord.0.neighbors() {
                if let Some(&n) = map.0.get(&neighbor)
                    && loaded.contains(n)
                {
                    commands.entity(n).insert(NeedsMesh);
                }
            }
        }
    }
}
