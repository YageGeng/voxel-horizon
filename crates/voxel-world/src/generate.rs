//! Terrain generation tasks: dispatch, collection and neighbour marking.

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use bevy::tasks::futures::check_ready;
use voxel_assets::{Blocks, ContentFailure, WorldgenSettings};
use voxel_block::BlockRegistry;
use voxel_chunk::{Chunk, ChunkPos, LocalPos};
use voxel_core::WorldSeed;
use voxel_worldgen::{
    TerrainGenerator, TerrainSurface, WorldgenConfig, WorldgenError,
};

use crate::connections::GeneratedConnections;
use crate::streaming::Streaming;
use crate::task::{QueuedOutcome, TaskOutcome};
use crate::{
    ChunkCoord, ChunkData, ChunkEntity, ChunkMap, Edited, GenTask, NeedsMesh,
    Retries, StreamingStats, Unsaved,
};

/// Only the integrated server owns the save while the title is waiting for startup.
#[derive(Default)]
pub struct WorldPreparation(AtomicBool);

impl WorldPreparation {
    /// Let an abandoned launch stop at the next save ownership boundary.
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    /// Startup no longer has a separate terrain process or generation progress stream.
    pub fn cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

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

/// Retain ownership of a failed layer while freeing the worker slot during backoff.
#[derive(Component)]
pub(crate) struct RetryAfter(std::time::Duration);

/// Account for ordinary, retry and biome work at one admission point per update.
#[derive(SystemParam)]
pub(crate) struct GenerationWorkers<'w, 's> {
    running: Query<'w, 's, (), With<GenTask>>,
    waiting: Query<'w, 's, (Entity, &'static ChunkCoord, &'static RetryAfter)>,
    biomes: ResMut<'w, crate::biomes::BiomeJobs>,
}

impl GenTask {
    /// Starts a generation task for `pos`.
    fn spawn(generator: &Generator, pos: ChunkPos) -> Self {
        let generator = Arc::clone(&generator.0);
        let span = tracing::debug_span!("generate", chunk = ?pos.0);
        // Generation and restore contribute to the same worker wait distribution.
        Self(TaskOutcome::spawn_with_wait(span, move || {
            generator.generate_with_connections(pos)
        }))
    }

    /// Starts generation for the nearest queued chunks while fewer than
    /// `max_in_flight` generations run.
    pub(crate) fn dispatch(
        mut commands: Commands<'_, '_>,
        mut streaming: Streaming<'_>,
        generator: Res<'_, Generator>,
        mut workers: GenerationWorkers<'_, '_>,
        time: Res<'_, Time>,
    ) {
        let mut active = workers.running.iter().len();
        let limit = streaming.planner.allowance(streaming.config.max_in_flight);
        if generator.is_changed() {
            *workers.biomes = default();
        }
        active += workers.biomes.schedule(
            &streaming.map,
            &generator,
            limit.saturating_sub(active),
        );
        for (entity, coord, retry) in &workers.waiting {
            if active >= limit {
                break;
            }
            if time.elapsed() < retry.0
                || !streaming.planner.covers_column(coord.0.0.xz(), 0)
            {
                continue;
            }
            let task = streaming.task(&generator, coord.0);
            commands.entity(entity).remove::<RetryAfter>().insert(task);
            active += 1;
        }
        streaming.spawn_queued(&mut commands, &generator, active);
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
    /// Retries must read the saved edit again instead of silently regenerating its original terrain.
    fn task(&self, generator: &Generator, pos: ChunkPos) -> GenTask {
        self.save
            .as_deref()
            .filter(|save| save.has(pos))
            .map_or_else(
                || GenTask::spawn(generator, pos),
                // An indexed edit must never be replaced by a freshly generated layer.
                |save| save.restore(pos),
            )
    }

    /// Pops the nearest queued positions and spawns their chunk entities
    /// until `in_flight` generations run. Positions already loaded or no
    /// longer in range are skipped; edited chunks come back from
    /// `EditedChunks` and saved ones from disk without regenerating.
    fn spawn_queued(
        &mut self,
        commands: &mut Commands<'_, '_>,
        generator: &Generator,
        in_flight: usize,
    ) {
        // Complete whole requested stacks before speculative layers. The map
        // deduplicates overlapping requests and obsolete entries in the heap.
        let mut demand = std::mem::take(&mut self.planner.demand);
        demand.sort_by_key(|(rank, _)| *rank);
        let mut requested = demand.drain(..).flat_map(|(_, key)| {
            (ChunkPos::MIN_Y..ChunkPos::MAX_Y)
                .map(move |y| ChunkPos(IVec3::new(key.x, y, key.y)))
        });
        // Cache hits cost main-thread entity work but use no worker slots.
        // Bound them separately so small pools can still restore a full stack.
        let mut restores = self.planner.allowance(voxel_chunk::SkyScan::LAYERS);
        let mut free = self
            .planner
            .allowance(self.config.max_in_flight)
            .saturating_sub(in_flight);
        while free > 0 && restores > 0 {
            let Some(pos) = self.planner.next(&mut requested) else {
                break;
            };
            if self.map.0.contains_key(&pos) {
                continue;
            }
            let at = Transform::from_translation(pos.origin().as_vec3());
            let mut entity = commands.spawn((ChunkEntity, ChunkCoord(pos), at));
            if let Some(data) = self.edited.0.remove(&pos) {
                restores -= 1;
                // A cached chunk may still be on its way to disk.
                entity.insert((ChunkData(data), Edited, Unsaved));
                self.map.0.insert(pos, entity.id());
                continue;
            }
            // Seeded layers need no disk record. The edit transaction marks actual changes dirty.
            free -= 1;
            entity.insert(self.task(generator, pos));
            if self.save.as_deref().is_some_and(|save| save.has(pos)) {
                entity.insert(Edited);
            }
            self.map.0.reserve(pos, entity.id());
        }
        drop(requested);
        self.planner.demand = demand;
        self.stats.queued = self.planner.queued();
    }
}

/// What finishing a generation task touches.
#[derive(SystemParam)]
pub(crate) struct GenResults<'w, 's> {
    commands: Commands<'w, 's>,
    map: ResMut<'w, ChunkMap>,
    stats: ResMut<'w, StreamingStats>,
    time: Res<'w, Time>,
}

impl GenResults<'_, '_> {
    /// Publish successful terrain and delay failed jobs without losing their reservations.
    fn finish(
        &mut self,
        entity: Entity,
        pos: ChunkPos,
        retried: u8,
        outcome: QueuedOutcome<(Chunk, Vec<LocalPos>)>,
    ) {
        match outcome.value {
            Ok((wait, (chunk, connections))) => {
                // Polling latency must not inflate worker queue time.
                self.stats.record_gen(outcome.elapsed, wait);
                self.map.0.finish(pos);
                if outcome.elapsed > StreamingStats::SLOW_TASK {
                    tracing::warn!(
                        "chunk {:?} generation took {} ms",
                        pos.0,
                        outcome.elapsed.as_millis()
                    );
                }
                let mut ready = self.commands.entity(entity);
                ready
                    .remove::<(GenTask, Retries)>()
                    .insert(ChunkData(Arc::new(chunk)));
                if !connections.is_empty() {
                    ready.insert(GeneratedConnections::from(connections));
                }
            },
            Err(message) => {
                // The reservation stays in the index. A moving view can safely retire it while
                // a stationary subscriber will retry it without needing a second replan.
                let delay =
                    std::time::Duration::from_millis(100 << retried.min(6));
                tracing::warn!(
                    "chunk {:?} failed, retrying in {:?}: {}",
                    pos.0,
                    delay,
                    message
                );
                self.commands.entity(entity).remove::<GenTask>().insert((
                    RetryAfter(self.time.elapsed() + delay),
                    Retries(retried.saturating_add(1)),
                ));
            },
        }
    }
}

impl NeedsMesh {
    /// Flags new chunks and their loaded neighbours for (re)meshing.
    pub(crate) fn mark_new_chunks(
        mut commands: Commands<'_, '_>,
        added: Query<'_, '_, &ChunkCoord, Added<ChunkData>>,
        clean: Query<'_, '_, (), (With<ChunkData>, Without<NeedsMesh>)>,
        map: Res<'_, ChunkMap>,
    ) {
        // A whole stack may arrive together. Issue at most one command per dirty mesh.
        for entity in map.0.affected(added.iter().map(|coord| coord.0)) {
            if clean.contains(entity) {
                commands.entity(entity).insert(NeedsMesh);
            }
        }
    }
}
