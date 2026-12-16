//! Persist changed chunks and publish coordinated player and world snapshots.

mod checkpoint;
mod codec;
mod entities;
mod level;
mod region;
mod root;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use bevy::prelude::*;
use bevy::tasks::futures::check_ready;
use bevy::tasks::{ComputeTaskPool, IoTaskPool, Task, block_on};
use serde::Serialize;
use serde::de::DeserializeOwned;
use voxel_block::BlockRegistry;
use voxel_chunk::{Chunk, ChunkPos};
use voxel_core::{DayTime, GameState, PlayerId};

use crate::task::TaskOutcome;
use crate::{ChunkCoord, ChunkData, EditedChunks, GenTask, Generator};
use checkpoint::Checkpoint;
use codec::ChunkCodec;
use entities::EntitiesFile;
pub use entities::WorldEntities;

/// Capture players and world entities at the same simulation boundary as the chunk snapshot.
#[derive(Event)]
pub struct CheckpointReady {
    /// Exit and disconnect barriers require publication before returning.
    pub wait: bool,
    /// Carry only active work across deferred command delivery.
    pub chunk_time: Duration,
}

impl CheckpointReady {
    /// Resume the stopwatch at the accumulated chunk time, excluding time in the command queue.
    pub fn resume(&self) -> Instant {
        let now = Instant::now();
        now.checked_sub(self.chunk_time).unwrap_or(now)
    }
}

/// A synchronous chunk barrier failed before any entity capture or publication was allowed.
#[derive(Event)]
pub struct CheckpointWriteFailed {
    pub blocked: Duration,
}

/// Only a successful publication replaces this in-memory observation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CheckpointTiming {
    /// Wall-clock time of the atomic root manifest replacement, before cleanup.
    pub finished: SystemTime,
    pub blocked: Duration,
    pub background: bool,
}
pub use level::{ItemNames, Level, SavedComponents, SavedSlot, SavedStack};
use region::{RegionPos, RegionStore};
pub use root::SaveRoot;

/// Why saved data could not be read or written.
#[derive(Debug, thiserror::Error)]
pub enum SaveError {
    /// The file system refused a read or a write.
    #[error("{0}")]
    Io(#[from] io::Error),
    /// A JSON file does not match its format.
    #[error("{0}")]
    Json(#[from] serde_json::Error),
    /// Saved bytes do not match their format.
    #[error("corrupt save data: {0}")]
    Corrupt(String),
    /// The content pack's terrain rules do not compile with the world's seed.
    #[error("{0}")]
    Terrain(#[from] voxel_worldgen::WorldgenError),
}

/// Little-endian integers of the saved binary formats.
pub(crate) trait ReadLe: Read {
    /// Reads a little-endian `u16`.
    fn u16_le(&mut self) -> io::Result<u16> {
        let mut bytes = [0; 2];
        self.read_exact(&mut bytes)?;
        Ok(u16::from_le_bytes(bytes))
    }

    /// Reads a little-endian `u32`.
    fn u32_le(&mut self) -> io::Result<u32> {
        let mut bytes = [0; 4];
        self.read_exact(&mut bytes)?;
        Ok(u32::from_le_bytes(bytes))
    }
}

impl<R: Read + ?Sized> ReadLe for R {}

/// Writes `bytes` to a temporary file beside `path`, flushes it to disk and renames it over
/// `path`, so that a crash leaves either the old file or the new one.
fn replace_file(path: &Path, bytes: &[u8]) -> Result<(), SaveError> {
    replace_with(path, |file| Ok(file.write_all(bytes)?))
}

/// Publish a streamed file only after the entire replacement is durable.
fn replace_with(
    path: &Path,
    write: impl FnOnce(&mut std::fs::File) -> Result<(), SaveError>,
) -> Result<(), SaveError> {
    let mut temporary = path.as_os_str().to_owned();
    temporary.push(".tmp");
    let mut file = std::fs::File::create(&temporary)?;
    write(&mut file)?;
    file.sync_all()?;
    std::fs::rename(&temporary, path)?;
    Ok(())
}

/// Asks the played world to save. Every unsaved loaded chunk is queued for writing; with
/// `wait`, the save finishes writing everything before returning, as before quitting.
#[derive(Clone, Copy, Debug, Event)]
pub struct SaveWorld {
    /// Whether to block until every chunk is on disk.
    pub wait: bool,
}

/// An edit or simulation change that cannot be reproduced by the seeded generator.
#[derive(Clone, Copy, Component, Debug, Default)]
pub struct Unsaved;

/// A chunk snapshot handed to a write: its position, its data, and the loaded entity it was
/// taken from, or `None` for chunks waiting unloaded in [`EditedChunks`].
type Snapshot = (ChunkPos, Arc<Chunk>, Option<Entity>);

/// A finished write: each snapshot and whether its region reached the disk.
type Written = Vec<(Snapshot, bool)>;

/// Results are applied on the owning ECS thread after all disk operations have completed.
struct CompletedWrite {
    chunks: Written,
    // Carry the worker's completion time, independent of when the next update polls it.
    manifest: Option<(Checkpoint, CheckpointTiming)>,
}

/// The played world's folder and its chunk store. Present only while a saved world is
/// played; without it, edited chunks stay in memory when they unload, as before.
#[derive(Resource, typed_builder::TypedBuilder)]
#[builder(builder_method(vis = "pub(self)"), builder_type(vis = "pub(self)"))]
pub struct WorldSave {
    dir: PathBuf,
    #[builder(default)]
    checkpoint: Option<Checkpoint>,
    /// A failed save or a chunk-only flush must not advance the publication clock.
    #[builder(default)]
    last_checkpoint: Option<CheckpointTiming>,
    #[builder(default)]
    restored_entities: Option<EntitiesFile>,
    /// Validate and index wildlife before opening a writable generation.
    #[builder(default)]
    restored_animals: Option<crate::Animals>,
    level: Level,
    regions: Arc<RegionStore>,
    registry: Arc<BlockRegistry>,
    /// Chunks present in region files.
    saved: HashSet<ChunkPos>,
    /// Loaded chunks the next write takes along, queued by a save.
    #[builder(default)]
    requested: Vec<Snapshot>,
    /// Serialize access to the working files across unloads and coordinated checkpoints.
    #[builder(default)]
    #[builder(setter(skip))]
    writing: Option<Task<CompletedWrite>>,
    /// Coalesce autosave requests while the region writer is busy.
    #[builder(default)]
    autosave_pending: bool,
    /// Time left before writing again after a failed write.
    #[builder(default)]
    retry_in: Duration,
    autosave: Timer,
}

impl WorldSave {
    /// Return the last successful publication observed by this writer, across reporting windows.
    pub fn last_checkpoint(&self) -> Option<CheckpointTiming> {
        self.last_checkpoint
    }

    /// Vanilla autosave interval of 6000 game ticks.
    const AUTOSAVE: Duration = Duration::from_secs(300);
    /// Wait after a failed write, so that a full disk does not retry every frame.
    const RETRY: Duration = Duration::from_secs(5);

    /// Creates a world described by `level` in the new folder `dir`.
    ///
    /// # Errors
    /// [`SaveError`] when the folder cannot be created or already holds a world.
    pub fn create(
        dir: PathBuf,
        level: &Level,
        registry: Arc<BlockRegistry>,
    ) -> Result<Self, SaveError> {
        // A missing listing mirror must never allow replacing a committed world.
        if dir.join(Level::FILE).try_exists()?
            || dir.join(EntitiesFile::FILE).try_exists()?
            || dir.join("checkpoint.json").try_exists()?
        {
            return Err(SaveError::Corrupt(format!(
                "{} already holds a world",
                dir.display()
            )));
        }
        std::fs::create_dir_all(&dir)?;
        // Publish the listing only after the initial world snapshot is complete.
        replace_file(
            &dir.join(EntitiesFile::FILE),
            &serde_json::to_vec(&EntitiesFile::default())?,
        )?;
        replace_file(
            &dir.join(Level::FILE),
            &serde_json::to_vec_pretty(level)?,
        )?;
        tracing::info!(
            "created world {} with seed {} in {}",
            level.name,
            level.seed,
            dir.display()
        );
        Self::open(dir, registry)
    }

    /// Open the published data read-only. The owner must first validate pack compatibility,
    /// then enable a working generation before simulating a checkpoint-backed world.
    ///
    /// # Errors
    /// [`SaveError`] when metadata, entities or a region cannot be read, or the save format
    /// differs from [`Level::VERSION`].
    pub fn open(
        dir: PathBuf,
        registry: Arc<BlockRegistry>,
    ) -> Result<Self, SaveError> {
        // The manifest is the only authority once the first generation has been published.
        let checkpoint = Checkpoint::read(&dir)?;
        let base = checkpoint
            .as_ref()
            .map_or_else(|| dir.clone(), |c| c.directory(&dir));
        let level = Level::read(&base)?;
        if checkpoint.is_some() && !base.join("regions").is_dir() {
            return Err(SaveError::Corrupt(
                "missing checkpoint regions".into(),
            ));
        }
        let path = base.join(EntitiesFile::FILE);
        // Validate before any writer setup, using the same rules as raw publication.
        let (restored_entities, animals) = std::fs::read(&path)
            .map_err(SaveError::Io)
            .and_then(|bytes| EntitiesFile::decode(&bytes))
            .inspect_err(|error| {
                tracing::error!(
                    "cannot open world entities at {}: {}",
                    path.display(),
                    error
                );
            })?;
        let regions = RegionStore::new(base.join("regions"));
        let saved = regions.scan()?;
        tracing::info!(
            "opened world {} in {} with {} saved chunks",
            level.name,
            dir.display(),
            saved.len()
        );
        let save = Self::builder()
            .checkpoint(checkpoint)
            .restored_entities(Some(restored_entities))
            .restored_animals(Some(animals))
            .dir(dir)
            .level(level)
            .regions(Arc::new(regions))
            .registry(registry)
            .saved(saved)
            .autosave(Timer::new(Self::AUTOSAVE, TimerMode::Repeating))
            .build();
        // ServerConfig checks saved diets before it acquires the writer and touches working/.
        Ok(save)
    }

    /// Require the current content pack to support every saved species before session startup.
    pub fn check_animal_foods(
        &self,
        foods: &voxel_assets::AnimalFoods,
    ) -> Result<(), SaveError> {
        if let Some(animals) = &self.restored_animals {
            animals.check_diets(foods)?;
        }
        Ok(())
    }

    /// The world's metadata, including its spawn cell and pending starter chest.
    #[must_use]
    pub fn level(&self) -> &Level {
        &self.level
    }

    /// Records the selected world spawn for the next write of `level.json`.
    pub fn set_spawn(&mut self, spawn: IVec3) {
        self.level.spawn = Some(spawn.to_array());
    }

    /// Records whether the starter chest still needs to be placed.
    pub fn set_starter_chest(&mut self, pending: bool) {
        self.level.starter_chest = pending;
    }

    /// Reads the record for `id`, returning `None` when this player has no save.
    ///
    /// # Errors
    /// Returns a [`SaveError`] if the file cannot be read or decoded.
    pub fn read_player<T: DeserializeOwned>(
        &self,
        id: &PlayerId,
    ) -> Result<Option<T>, SaveError> {
        if self.checkpoint.is_some() {
            return self.read_player_checkpoint(id);
        }
        self.read_json(&format!("players/{}.json", id.as_str()))
    }

    /// Atomically replaces the record for `id`, creating the player directory as needed.
    ///
    /// # Errors
    /// Returns a [`SaveError`] if the value cannot be encoded or the file cannot be replaced.
    pub fn write_player<T: Serialize>(
        &self,
        id: &PlayerId,
        value: &T,
    ) -> Result<(), SaveError> {
        std::fs::create_dir_all(self.dir.join("players"))?;
        self.write_json(&format!("players/{}.json", id.as_str()), value)
    }

    /// Plays this world: its terrain follows `pack`'s rules with the world's own seed.
    /// Leaving the game state ends the visit and drops the save again.
    ///
    /// # Errors
    /// [`SaveError::Terrain`] when the rules do not compile with that seed.
    pub fn enter(
        mut self,
        commands: &mut Commands<'_, '_>,
        pack: &Generator,
    ) -> Result<(), SaveError> {
        let mut config = pack.config().clone();
        config.seed = self.level.seed;
        let generator = Generator::from_config(config, &self.registry)?;
        // Standalone callers have no ServerConfig to isolate an existing generation.
        if self.checkpoint.is_some() {
            self.enable_checkpoints()?;
        }
        // Each region will be generated lazily when the player reaches it.
        tracing::info!(
            "entering world {} with seed {} from {}",
            self.level.name,
            self.level.seed,
            self.dir.display()
        );
        commands.insert_resource(generator);
        commands.insert_resource(self);
        commands.set_state(GameState::InGame);
        Ok(())
    }

    /// Reads JSON file `name` of the world's folder, `None` when it does not exist.
    ///
    /// # Errors
    /// [`SaveError`] when the file cannot be read or does not hold a `T`.
    pub fn read_json<T: DeserializeOwned>(
        &self,
        name: &str,
    ) -> Result<Option<T>, SaveError> {
        match std::fs::read(self.dir.join(name)) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            bytes => Ok(Some(serde_json::from_slice(&bytes?)?)),
        }
    }

    /// Replaces JSON file `name` of the world's folder with `value`.
    ///
    /// # Errors
    /// [`SaveError`] when the file cannot be written.
    pub fn write_json<T: Serialize>(
        &self,
        name: &str,
        value: &T,
    ) -> Result<(), SaveError> {
        replace_file(&self.dir.join(name), &serde_json::to_vec_pretty(value)?)
    }

    /// Whether chunk `pos` has saved data to read instead of generating it.
    pub(crate) fn has(&self, pos: ChunkPos) -> bool {
        self.saved.contains(&pos)
    }

    /// Expose only the saved position index for lazy landmark discovery.
    pub(crate) fn saved_positions(
        &self,
    ) -> impl Iterator<Item = ChunkPos> + '_ {
        self.saved.iter().copied()
    }

    /// Share snapshot decoding between regular streaming and out-of-view surveys.
    pub(crate) fn chunk_reader(
        &self,
        pos: ChunkPos,
    ) -> impl FnOnce() -> Result<Option<Chunk>, SaveError> + Send + 'static + use<>
    {
        let regions = Arc::clone(&self.regions);
        let registry = Arc::clone(&self.registry);
        move || {
            regions
                .read(pos)?
                .map(|blob| {
                    ChunkCodec {
                        registry: &registry,
                    }
                    .decode(&blob)
                })
                .transpose()
        }
    }

    /// Starts reading saved chunk `pos`. A chunk whose data cannot be read is generated
    /// again, with an error in the log.
    pub(crate) fn restore(
        &self,
        generator: &Generator,
        pos: ChunkPos,
    ) -> GenTask {
        // Resolve the same region and registry pair for both kinds of reader.
        let read = self.chunk_reader(pos);
        let generator = Arc::clone(&generator.0);
        let span = tracing::debug_span!("restore", chunk = ?pos.0);
        // Restores occupy the same measured slots as fresh generation.
        GenTask(TaskOutcome::spawn_with_wait(span, move || match read() {
            Ok(Some(chunk)) => (chunk, Vec::new()),
            Ok(None) => generator.generate_with_connections(pos),
            Err(error) => {
                tracing::error!(
                    "cannot read saved chunk {:?}, generating it again: {}",
                    pos.0,
                    error
                );
                generator.generate_with_connections(pos)
            },
        }))
    }

    /// Takes everything waiting to be written: chunks unloaded into `cache` and loaded
    /// chunks a save queued.
    fn batch(&mut self, cache: &EditedChunks) -> Vec<Snapshot> {
        let mut batch: Vec<Snapshot> = cache
            .0
            .iter()
            .map(|(pos, data)| (*pos, Arc::clone(data), None))
            .collect();
        batch.append(&mut self.requested);
        batch
    }

    /// Encodes `batch` and writes each region it touches once, regions in parallel,
    /// reporting per chunk whether its region was written.
    fn write(
        regions: &RegionStore,
        registry: &BlockRegistry,
        batch: Vec<Snapshot>,
    ) -> Written {
        let codec = ChunkCodec { registry };
        let mut by_region: HashMap<RegionPos, Vec<Snapshot>> = HashMap::new();
        for snapshot in batch {
            by_region
                .entry(RegionPos::from(snapshot.0))
                .or_default()
                .push(snapshot);
        }
        let codec = &codec;
        // Regions share no file, so they compress and write independently.
        ComputeTaskPool::get()
            .scope(|scope| {
                for (region, snapshots) in by_region {
                    scope.spawn(async move {
                        let blobs: Result<BTreeMap<u16, Vec<u8>>, SaveError> =
                            snapshots
                                .iter()
                                .map(|(pos, data, _)| {
                                    Ok((
                                        RegionPos::slot(*pos),
                                        codec.encode(data)?,
                                    ))
                                })
                                .collect();
                        let result = blobs
                            .and_then(|blobs| regions.write(region, &blobs));
                        if let Err(error) = &result {
                            tracing::error!(
                                "cannot write {} chunks of region {:?}: {}",
                                snapshots.len(),
                                region,
                                error
                            );
                        }
                        let ok = result.is_ok();
                        snapshots
                            .into_iter()
                            .map(|s| (s, ok))
                            .collect::<Vec<_>>()
                    });
                }
            })
            .into_iter()
            .flatten()
            .collect()
    }

    /// Records a finished write: written chunks leave `cache` and lose [`Unsaved`] unless
    /// they changed since their snapshot; failed ones stay queued for a later write.
    fn finish(
        &mut self,
        written: Written,
        cache: &mut EditedChunks,
        chunks: &Query<'_, '_, &ChunkData>,
        commands: &mut Commands<'_, '_>,
    ) {
        let mut failed = 0;
        for ((pos, data, entity), ok) in written {
            if !ok {
                failed += 1;
                continue;
            }
            self.saved.insert(pos);
            if cache.0.get(&pos).is_some_and(|c| Arc::ptr_eq(c, &data)) {
                cache.0.remove(&pos);
            }
            if let Some(entity) = entity
                && chunks.get(entity).is_ok_and(|c| Arc::ptr_eq(&c.0, &data))
            {
                commands.entity(entity).try_remove::<Unsaved>();
            }
        }
        if failed > 0 {
            self.retry_in = Self::RETRY;
            tracing::warn!(
                "{} chunks stay unsaved, retrying in {} s",
                failed,
                Self::RETRY.as_secs()
            );
        }
    }

    /// Keep the current clock and live edits when publishing a background checkpoint.
    fn complete(
        &mut self,
        result: CompletedWrite,
        cache: &mut EditedChunks,
        chunks: &Query<'_, '_, &ChunkData>,
        commands: &mut Commands<'_, '_>,
    ) {
        // Publish the timing only when switching to the corresponding successful manifest.
        if let Some((manifest, timing)) = result.manifest {
            self.checkpoint = Some(manifest);
            self.last_checkpoint = Some(timing);
        }
        self.finish(result.chunks, cache, chunks, commands);
    }

    /// Collects the background write once it finishes and starts the next one for chunks
    /// that unloaded or were queued meanwhile.
    pub(crate) fn flush(
        time: Res<'_, Time>,
        mut save: ResMut<'_, Self>,
        mut cache: ResMut<'_, EditedChunks>,
        chunks: Query<'_, '_, &ChunkData>,
        mut commands: Commands<'_, '_>,
    ) {
        let save = &mut *save;
        // Merely inspecting a published generation must never write into its immutable regions.
        if save.checkpoint.is_some() && save.regions.writer.is_none() {
            return;
        }
        if let Some(task) = &mut save.writing {
            let Some(written) = check_ready(task) else {
                return;
            };
            save.writing = None;
            save.complete(written, &mut cache, &chunks, &mut commands);
        }
        if std::mem::take(&mut save.autosave_pending) {
            // Re-capture a coherent snapshot once the preceding write is complete.
            commands.trigger(SaveWorld { wait: false });
            return;
        }
        save.retry_in = save.retry_in.saturating_sub(time.delta());
        if !save.retry_in.is_zero()
            || (cache.0.is_empty() && save.requested.is_empty())
        {
            return;
        }
        let batch = save.batch(&cache);
        tracing::debug!("writing {} chunks in the background", batch.len());
        let regions = Arc::clone(&save.regions);
        let registry = Arc::clone(&save.registry);
        save.writing = Some(IoTaskPool::get().spawn(async move {
            CompletedWrite {
                chunks: Self::write(&regions, &registry, batch),
                manifest: None,
            }
        }));
    }

    /// Queues every unsaved loaded chunk; with [`SaveWorld::wait`], also waits for the
    /// running write and writes everything left before returning. `level.json` takes the
    /// clock's time of day.
    #[expect(
        clippy::too_many_arguments,
        reason = "an observer gets its context only as parameters: the save, the chunks it queues and the clock whose time it records"
    )]
    pub(crate) fn save(
        event: On<'_, '_, SaveWorld>,
        remote: Option<Res<'_, crate::RemoteWorld>>,
        save: Option<ResMut<'_, Self>>,
        unsaved: Query<
            '_,
            '_,
            (Entity, &ChunkCoord, &ChunkData),
            With<Unsaved>,
        >,
        chunks: Query<'_, '_, &ChunkData>,
        mut cache: ResMut<'_, EditedChunks>,
        day: Option<Res<'_, DayTime>>,
        mut commands: Commands<'_, '_>,
    ) {
        // Persistence belongs to the server for mirrored worlds.
        if remote.is_some() {
            return;
        }
        let Some(mut save) = save else {
            return;
        };
        // A read-only manifest is not a legacy standalone save.
        if save.checkpoint.is_some() && save.regions.writer.is_none() {
            return;
        }
        // Never block a simulation tick on a previous writer. A shutdown drains it below.
        if !event.wait && save.writing.is_some() {
            save.autosave_pending = true;
            return;
        }
        save.autosave_pending = false;
        let started = Instant::now();
        if let Some(day) = day {
            save.level.day_time = day.ticks;
        }
        save.requested = unsaved
            .iter()
            .map(|(entity, coord, data)| {
                (coord.0, Arc::clone(&data.0), Some(entity))
            })
            .collect();
        save.autosave.reset();
        save.level.last_played = Level::now();
        // Coordinated saves refresh the listing only after publication.
        if save.regions.writer.is_none()
            && let Err(error) = save.write_json(Level::FILE, &save.level)
        {
            tracing::error!("cannot write {}: {}", Level::FILE, error);
        }
        tracing::info!(
            "saving world {}: {} loaded and {} unloaded chunks to write",
            save.dir.display(),
            save.requested.len(),
            cache.0.len()
        );
        if !event.wait {
            if save.regions.writer.is_some() {
                // The server supplies player and entity bytes before dispatching this same batch.
                save.requested = save.batch(&cache);
                // Restore the same clock when the deferred player/entity capture runs.
                commands.trigger(CheckpointReady {
                    wait: false,
                    chunk_time: started.elapsed(),
                });
            }
            return;
        }
        if let Some(task) = save.writing.take() {
            let written = block_on(task);
            save.complete(written, &mut cache, &chunks, &mut commands);
        }
        let batch = save.batch(&cache);
        let count = batch.len();
        let written = Self::write(&save.regions, &save.registry, batch);
        let complete = written.iter().all(|(_, ok)| *ok);
        save.finish(written, &mut cache, &chunks, &mut commands);
        if !complete {
            // A failed barrier still blocked the simulation. Never invite publication
            // of a partial generation, and keep the failed chunks dirty for retry.
            if save.regions.writer.is_some() {
                commands.trigger(CheckpointWriteFailed {
                    blocked: started.elapsed(),
                });
            }
            return;
        }
        if save.regions.writer.is_some() {
            // Successful barriers are timed together with the deferred entity capture.
            commands.trigger(CheckpointReady {
                wait: true,
                chunk_time: started.elapsed(),
            });
        }
        tracing::info!(
            "saved world {}: wrote {} chunks in {} ms",
            save.dir.display(),
            count,
            started.elapsed().as_millis()
        );
    }

    /// Sets the clock to the saved time of day when the world is entered, running.
    pub(crate) fn resume(save: Res<'_, Self>, mut commands: Commands<'_, '_>) {
        tracing::info!(
            "world {} resumes at day time {}",
            save.level.name,
            save.level.day_time
        );
        commands.insert_resource(DayTime {
            ticks: save.level.day_time,
            advance: true,
        });
    }

    /// Saves in the background every [`Self::AUTOSAVE`].
    pub(crate) fn autosave(
        time: Res<'_, Time>,
        mut save: ResMut<'_, Self>,
        mut commands: Commands<'_, '_>,
    ) {
        if save.autosave.tick(time.delta()).just_finished() {
            commands.trigger(SaveWorld { wait: false });
        }
    }

    /// Saves everything before the app exits.
    pub(crate) fn save_on_exit(
        mut exits: MessageReader<'_, '_, AppExit>,
        mut commands: Commands<'_, '_>,
    ) {
        if exits.read().next().is_some() {
            commands.trigger(SaveWorld { wait: true });
        }
    }
}
