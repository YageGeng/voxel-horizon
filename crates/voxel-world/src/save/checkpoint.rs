//! Durable publication of a generation and copy-on-write player and region snapshots.

use std::{
    collections::{BTreeMap, HashSet},
    fs::{self, File},
    path::{Path, PathBuf},
    time::{Instant, SystemTime},
};

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use typed_builder::TypedBuilder;
use voxel_core::PlayerId;

use super::{
    CheckpointTiming, EntitiesFile, Level, RegionStore, SaveError, WorldSave,
    replace_file,
};

#[derive(Clone, Deserialize, Serialize, TypedBuilder)]
#[serde(deny_unknown_fields)]
pub struct Checkpoint {
    generation: u64,
    pub(super) level: String,
    pub(super) entities: String,
    players: BTreeMap<PlayerId, String>,
}

impl Checkpoint {
    /// Loads only a published manifest and checks that every path belongs to its generation.
    pub(super) fn read(dir: &Path) -> Result<Option<Self>, SaveError> {
        let manifest = dir.join("checkpoint.json");
        if !manifest.try_exists()? {
            return Ok(None);
        }
        let value: Self = serde_json::from_slice(&fs::read(manifest)?)?;
        let generation = value.generation;
        let prefix = format!("checkpoints/g{generation}");
        if value.level != format!("{prefix}/{}", Level::FILE)
            || value.entities != format!("{prefix}/{}", EntitiesFile::FILE)
            || !value.players.iter().all(|(id, path)| {
                let Some((number, _)) = path
                    .strip_prefix("checkpoints/g")
                    .and_then(|p| p.split_once('/'))
                else {
                    return false;
                };
                number.parse::<u64>().is_ok_and(|g| {
                    g <= generation
                        && *path
                            == format!(
                                "checkpoints/g{g}/players/{}.json",
                                id.as_str()
                            )
                })
            })
        {
            return Err(SaveError::Corrupt("invalid checkpoint paths".into()));
        }
        Ok(Some(value))
    }

    /// Finds the directory containing this generation's immutable region links.
    pub(super) fn directory(&self, root: &Path) -> PathBuf {
        root.join(format!("checkpoints/g{}", self.generation))
    }

    /// Removes obsolete generations, retaining only referenced players in older generations.
    fn prune(&self, root: &Path) -> Result<(), SaveError> {
        let current = self.directory(root);
        let retained: HashSet<_> =
            self.players.values().map(|path| root.join(path)).collect();
        let parents: HashSet<_> = retained
            .iter()
            .filter_map(|p| p.parent().and_then(Path::parent))
            .collect();
        for entry in fs::read_dir(root.join("checkpoints"))? {
            let entry = entry?;
            let dir = entry.path();
            if dir == current
                || !entry.file_name().to_str().is_some_and(|n| {
                    n.strip_prefix('g')
                        .is_some_and(|s| s.parse::<u64>().is_ok())
                })
            {
                continue;
            }
            if !parents.contains(dir.as_path()) {
                fs::remove_dir_all(dir)?;
                continue;
            }
            for child in fs::read_dir(&dir)? {
                let child = child?;
                if child.file_name() == "players" {
                    for player in fs::read_dir(child.path())? {
                        let file = player?.path();
                        if !retained.contains(&file) {
                            fs::remove_file(file)?;
                        }
                    }
                } else if child.file_type()?.is_dir() {
                    fs::remove_dir_all(child.path())?;
                } else {
                    fs::remove_file(child.path())?;
                }
            }
        }
        Ok(())
    }
}

impl WorldSave {
    /// Isolates background region writes from the committed generation before simulation begins.
    pub fn enable_checkpoints(&mut self) -> Result<(), SaveError> {
        if self.regions.writer.is_some() {
            return Ok(());
        }
        let dir = self.dir.join("checkpoints");
        fs::create_dir_all(&dir)?;
        let lock = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(dir.join("writer.lock"))?;
        lock.try_lock().map_err(std::io::Error::from)?;
        // A save opened before a competing writer published must be reopened.
        if Checkpoint::read(&self.dir)?.as_ref().map(|c| c.generation)
            != self.checkpoint.as_ref().map(|c| c.generation)
        {
            return Err(SaveError::Corrupt(
                "checkpoint changed since opening world".into(),
            ));
        }
        let working = dir.join("working");
        if working.try_exists()? {
            fs::remove_dir_all(&working)?;
        }
        self.regions.snapshot_into(&working)?;
        let mut regions = RegionStore::new(working);
        regions.writer = Some(lock);
        self.regions = std::sync::Arc::new(regions);
        Ok(())
    }

    /// Reads a player's last published snapshot; an absent manifest entry denotes a new player.
    pub fn read_player_checkpoint<T: DeserializeOwned>(
        &self,
        id: &PlayerId,
    ) -> Result<Option<T>, SaveError> {
        self.checkpoint
            .as_ref()
            .and_then(|c| c.players.get(id))
            .map(|p| Ok(serde_json::from_slice(&fs::read(self.dir.join(p))?)?))
            .transpose()
    }

    /// Publishes metadata, settled players, entities and the flushed region files together.
    pub fn commit_checkpoint(
        &mut self,
        level: &Level,
        entities_json: &[u8],
        players: &BTreeMap<PlayerId, Vec<u8>>,
    ) -> Result<u64, SaveError> {
        // Raw callers must satisfy exactly the loader's validation before writer setup.
        let started = Instant::now();
        EntitiesFile::decode(entities_json)?;
        self.commit_validated(level, entities_json, players, started)
    }

    /// Validate raw snapshots synchronously, before moving any queued chunks to the worker.
    pub fn queue_checkpoint(
        &mut self,
        entities: Vec<u8>,
        players: BTreeMap<PlayerId, Vec<u8>>,
    ) -> Result<(), SaveError> {
        // Charge validation to the submitting thread, never to the I/O worker.
        let started = Instant::now();
        EntitiesFile::decode(&entities)?;
        self.queue_validated(entities, players, started)
    }

    /// Capture checked simulation state inside the publication boundary. Keep the byte
    /// paths private so the server need not parse and reindex its own freshly built JSON.
    pub fn publish_entities(
        &mut self,
        entities: &super::WorldEntities<'_, '_>,
        names: &super::ItemNames<'_>,
        players: BTreeMap<PlayerId, Vec<u8>>,
        wait: bool,
        started: Instant,
    ) -> Result<Option<u64>, SaveError> {
        let bytes = entities.checkpoint_bytes(names)?;
        // The observer has already captured chunks and players on this same thread.
        if !wait {
            self.queue_validated(bytes, players, started)?;
            return Ok(None);
        }
        self.commit_validated(&self.level.clone(), &bytes, &players, started)
            .map(Some)
    }

    /// Publish an already validated snapshot after the synchronous chunk barrier.
    fn commit_validated(
        &mut self,
        level: &Level,
        entities_json: &[u8],
        players: &BTreeMap<PlayerId, Vec<u8>>,
        started: Instant,
    ) -> Result<u64, SaveError> {
        // A checkpoint may only link a stable set of region files after the chunk barrier.
        if self.writing.is_some() || !self.requested.is_empty() {
            return Err(
                std::io::Error::other("chunk writes still pending").into()
            );
        }
        self.enable_checkpoints()?;
        let writer = Publisher::from(&*self);
        let (manifest, finished) =
            writer.publish(level, entities_json, players)?;
        let generation = manifest.generation;
        writer.prune(&manifest);
        self.checkpoint = Some(manifest);
        self.level.clone_from(level);
        // Include synchronous cleanup since the simulation cannot resume until it returns.
        self.last_checkpoint = Some(CheckpointTiming {
            finished,
            blocked: started.elapsed(),
            background: false,
        });
        Ok(generation)
    }

    /// Queue compression, file synchronization, and atomic publication together on the I/O pool.
    fn queue_validated(
        &mut self,
        entities: Vec<u8>,
        players: BTreeMap<PlayerId, Vec<u8>>,
        started: Instant,
    ) -> Result<(), SaveError> {
        if self.writing.is_some() || self.regions.writer.is_none() {
            return Err(
                std::io::Error::other("checkpoint writer unavailable").into()
            );
        }
        let writer = Publisher::from(&*self);
        let registry = std::sync::Arc::clone(&self.registry);
        let level = self.level.clone();
        let batch = std::mem::take(&mut self.requested);
        // Queue delay and disk work do not block the caller of an asynchronous checkpoint.
        let blocked = started.elapsed();
        self.writing = Some(bevy::tasks::IoTaskPool::get().spawn(async move {
            // The simulation may still read the previous manifest until collection. Reclaim
            // only generations older than that manifest while running asynchronously.
            if let Some(previous) = &writer.previous {
                writer.prune(previous);
            }
            let chunks = Self::write(&writer.regions, &registry, batch);
            let manifest = if chunks.iter().all(|(_, ok)| *ok) {
                match writer.publish(&level, &entities, &players) {
                    Ok((m, finished)) => {
                        tracing::info!(
                            "published background checkpoint {}",
                            m.generation
                        );
                        // Never report a queued or failed generation as durable.
                        Some((
                            m,
                            CheckpointTiming {
                                finished,
                                blocked,
                                background: true,
                            },
                        ))
                    },
                    Err(e) => {
                        tracing::error!(
                            "cannot publish background checkpoint: {}",
                            e
                        );
                        None
                    },
                }
            } else {
                None
            };
            super::CompletedWrite { chunks, manifest }
        }));
        Ok(())
    }
}

/// Immutable inputs owned by either the synchronous barrier or the single background writer.
struct Publisher {
    dir: PathBuf,
    regions: std::sync::Arc<RegionStore>,
    previous: Option<Checkpoint>,
}

impl From<&WorldSave> for Publisher {
    /// Sharing the region store also holds the exclusive save lock until the job exits.
    fn from(save: &WorldSave) -> Self {
        Self {
            dir: save.dir.clone(),
            regions: std::sync::Arc::clone(&save.regions),
            previous: save.checkpoint.clone(),
        }
    }
}

impl Publisher {
    /// Remove unreachable generations only after readers have switched manifests.
    fn prune(&self, manifest: &Checkpoint) {
        if let Err(error) = manifest.prune(&self.dir) {
            tracing::warn!(
                "cannot prune checkpoint {}: {}",
                manifest.generation,
                error
            );
        }
    }

    /// Link stable region files and atomically replace the root manifest last.
    fn publish(
        &self,
        level: &Level,
        entities_json: &[u8],
        players: &BTreeMap<PlayerId, Vec<u8>>,
    ) -> Result<(Checkpoint, SystemTime), SaveError> {
        let previous = self.previous.as_ref();
        let generation = previous
            .map_or(0, |c| c.generation)
            .checked_add(1)
            .ok_or_else(|| {
                SaveError::Corrupt("checkpoint generation exhausted".into())
            })?;
        let prefix = format!("checkpoints/g{generation}");
        let dir = self.dir.join(&prefix);
        // A crash during staging can leave exactly the generation we are about to reuse.
        if dir.try_exists()? {
            fs::remove_dir_all(&dir)?;
        }
        fs::create_dir_all(dir.join("players"))?;
        let metadata = serde_json::to_vec_pretty(level)?;
        replace_file(&dir.join(Level::FILE), &metadata)?;
        replace_file(&dir.join(EntitiesFile::FILE), entities_json)?;
        let mut paths = previous.map(|c| c.players.clone()).unwrap_or_default();
        for (id, bytes) in players {
            let path = format!("{prefix}/players/{}.json", id.as_str());
            replace_file(&self.dir.join(&path), bytes)?;
            paths.insert(id.clone(), path);
        }
        self.regions.snapshot_into(&dir.join("regions"))?;
        let manifest = Checkpoint::builder()
            .generation(generation)
            .level(format!("{prefix}/{}", Level::FILE))
            .entities(format!("{prefix}/{}", EntitiesFile::FILE))
            .players(paths)
            .build();
        for path in [dir.join("players"), dir, self.dir.join("checkpoints")] {
            File::open(path)?.sync_all()?;
        }
        replace_file(
            &self.dir.join("checkpoint.json"),
            &serde_json::to_vec_pretty(&manifest)?,
        )?;
        // Rename is the publication point even if a later directory sync or cleanup fails.
        let finished = SystemTime::now();
        if let Err(error) = File::open(&self.dir).and_then(|f| f.sync_all()) {
            tracing::warn!(
                "checkpoint {} published but directory sync failed: {}",
                generation,
                error
            );
        }
        if let Err(error) = replace_file(&self.dir.join(Level::FILE), &metadata)
        {
            tracing::warn!(
                "cannot refresh world listing after checkpoint {}: {}",
                generation,
                error
            );
        }
        Ok((manifest, finished))
    }
}
