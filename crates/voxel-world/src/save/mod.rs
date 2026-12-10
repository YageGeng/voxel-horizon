//! Saving the played world to disk: every generated chunk goes into region files, written
//! behind the game on a background thread, and the rest of the world into JSON files.

mod codec;
mod entities;
mod level;
mod region;
mod root;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use bevy::prelude::*;
use bevy::tasks::futures::check_ready;
use bevy::tasks::{ComputeTaskPool, IoTaskPool, Task, block_on};
use serde::Serialize;
use serde::de::DeserializeOwned;
use voxel_block::BlockRegistry;
use voxel_chunk::{Chunk, ChunkPos};
use voxel_render::DayTime;

use voxel_assets::GameState;

use crate::task::TaskOutcome;
use crate::{ChunkCoord, ChunkData, EditedChunks, GenTask, Generator};
use codec::ChunkCodec;
pub(crate) use entities::WorldEntities;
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
    let mut temporary = path.as_os_str().to_owned();
    temporary.push(".tmp");
    let mut file = std::fs::File::create(&temporary)?;
    file.write_all(bytes)?;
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

/// Chunk data that differs from its saved copy, or was never saved.
#[derive(Clone, Copy, Component, Debug, Default)]
pub struct Unsaved;

/// A chunk snapshot handed to a write: its position, its data, and the loaded entity it was
/// taken from, or `None` for chunks waiting unloaded in [`EditedChunks`].
type Snapshot = (ChunkPos, Arc<Chunk>, Option<Entity>);

/// A finished write: each snapshot and whether its region reached the disk.
type Written = Vec<(Snapshot, bool)>;

/// The played world's folder and its chunk store. Present only while a saved world is
/// played; without it, edited chunks stay in memory when they unload, as before.
#[derive(Resource)]
pub struct WorldSave {
    dir: PathBuf,
    level: Level,
    regions: Arc<RegionStore>,
    registry: Arc<BlockRegistry>,
    /// Chunks present in region files.
    saved: HashSet<ChunkPos>,
    /// Loaded chunks the next write takes along, queued by a save.
    requested: Vec<Snapshot>,
    /// The background write in progress; one at a time, so no two writes share a file.
    writing: Option<Task<Written>>,
    /// Time left before writing again after a failed write.
    retry_in: Duration,
    autosave: Timer,
}

impl WorldSave {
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
        if dir.join(Level::FILE).exists() {
            return Err(SaveError::Corrupt(format!(
                "{} already holds a world",
                dir.display()
            )));
        }
        std::fs::create_dir_all(&dir)?;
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

    /// Opens the world in folder `dir`, reading its description and which chunks its
    /// region files hold. Chunks are named against `registry`.
    ///
    /// # Errors
    /// [`SaveError`] when `level.json` or a region file cannot be read, or the world comes
    /// from a newer game.
    pub fn open(
        dir: PathBuf,
        registry: Arc<BlockRegistry>,
    ) -> Result<Self, SaveError> {
        let level = Level::read(&dir)?;
        let regions = RegionStore::new(dir.join("regions"));
        let saved = regions.scan()?;
        tracing::info!(
            "opened world {} in {} with {} saved chunks",
            level.name,
            dir.display(),
            saved.len()
        );
        Ok(Self {
            dir,
            level,
            regions: Arc::new(regions),
            registry,
            saved,
            requested: Vec::new(),
            writing: None,
            retry_in: Duration::ZERO,
            autosave: Timer::new(Self::AUTOSAVE, TimerMode::Repeating),
        })
    }

    /// The world's name, seed and play times.
    #[must_use]
    pub fn level(&self) -> &Level {
        &self.level
    }

    /// Plays this world: its terrain follows `pack`'s rules with the world's own seed.
    /// Leaving the game state ends the visit and drops the save again.
    ///
    /// # Errors
    /// [`SaveError::Terrain`] when the rules do not compile with that seed.
    pub fn enter(
        self,
        commands: &mut Commands<'_, '_>,
        pack: &Generator,
    ) -> Result<(), SaveError> {
        let mut config = pack.0.config().clone();
        config.seed = self.level.seed;
        let terrain =
            voxel_worldgen::TerrainGenerator::new(config, &self.registry)?;
        tracing::info!(
            "entering world {} with seed {} from {}",
            self.level.name,
            self.level.seed,
            self.dir.display()
        );
        commands.insert_resource(Generator(Arc::new(terrain)));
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

    /// Starts reading saved chunk `pos`. A chunk whose data cannot be read is generated
    /// again, with an error in the log.
    pub(crate) fn restore(
        &self,
        generator: &Generator,
        pos: ChunkPos,
    ) -> GenTask {
        let regions = Arc::clone(&self.regions);
        let registry = Arc::clone(&self.registry);
        let generator = Arc::clone(&generator.0);
        let span = tracing::debug_span!("restore", chunk = ?pos.0);
        GenTask(TaskOutcome::spawn(span, move || {
            let read = regions.read(pos).and_then(|blob| {
                blob.map(|blob| {
                    ChunkCodec {
                        registry: &registry,
                    }
                    .decode(&blob)
                })
                .transpose()
            });
            match read {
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
            }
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
        if let Some(task) = &mut save.writing {
            let Some(written) = check_ready(task) else {
                return;
            };
            save.writing = None;
            save.finish(written, &mut cache, &chunks, &mut commands);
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
        save.writing = Some(
            IoTaskPool::get()
                .spawn(async move { Self::write(&regions, &registry, batch) }),
        );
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
        let Some(mut save) = save else {
            return;
        };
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
        if let Err(error) = save.write_json(Level::FILE, &save.level) {
            tracing::error!("cannot write {}: {}", Level::FILE, error);
        }
        tracing::info!(
            "saving world {}: {} loaded and {} unloaded chunks to write",
            save.dir.display(),
            save.requested.len(),
            cache.0.len()
        );
        if !event.wait {
            return;
        }
        if let Some(task) = save.writing.take() {
            let written = block_on(task);
            save.finish(written, &mut cache, &chunks, &mut commands);
        }
        let batch = save.batch(&cache);
        let count = batch.len();
        let written = Self::write(&save.regions, &save.registry, batch);
        save.finish(written, &mut cache, &chunks, &mut commands);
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
