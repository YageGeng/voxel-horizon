//! Durable publication of a generation and copy-on-write player and region snapshots.

use std::{
    collections::{BTreeMap, HashSet, btree_map::Entry},
    fs::{self, File},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Instant, SystemTime},
};

use serde::{
    Deserialize, Deserializer, Serialize,
    de::{self, DeserializeOwned},
};
use typed_builder::TypedBuilder;
use voxel_block::BlockRegistry;
use voxel_chunk::ChunkPos;
use voxel_core::PlayerId;

use super::{
    CheckpointTiming, ChunkCodec, CompletedWrite, Directory, EntitiesFile,
    Kind, Level, RegionStore, SaveError, WorldSave, directory::Cleanup,
    read_regular, region::RegionInventory,
};

#[derive(Deserialize, Eq, PartialEq, Serialize, TypedBuilder)]
#[serde(deny_unknown_fields)]
pub struct Checkpoint {
    generation: u64,
    pub(super) level: String,
    pub(super) entities: String,
    // Losing an overwritten ID here would let pruning delete the hidden player's file.
    #[serde(deserialize_with = "Checkpoint::read_players")]
    players: BTreeMap<PlayerId, String>,
    // Decode old manifests far enough to report the authoritative level version.
    // Format seven requires an explicit inventory even when no regions exist.
    #[builder(default, setter(strip_option))]
    #[serde(default, deserialize_with = "Checkpoint::read_regions")]
    regions: Option<RegionInventory>,
}

/// Check each manifest key before deserializing its value so no record can hide another.
struct UniqueEntries<K, Record, V> {
    duplicate: fn(&K) -> String,
    value: fn(Record) -> V,
}

impl<'de, K: Deserialize<'de> + Ord, Record: Deserialize<'de>, V>
    de::Visitor<'de> for UniqueEntries<K, Record, V>
{
    type Value = BTreeMap<K, V>;

    /// Both inventories must be objects, including when they are empty.
    fn expecting(
        &self,
        formatter: &mut std::fmt::Formatter<'_>,
    ) -> std::fmt::Result {
        formatter.write_str("an object with unique keys")
    }

    /// Retain the original key and report it before a duplicate can overwrite its entry.
    fn visit_map<M: de::MapAccess<'de>>(
        self,
        mut map: M,
    ) -> Result<Self::Value, M::Error> {
        let mut entries = BTreeMap::new();
        while let Some(key) = map.next_key()? {
            match entries.entry(key) {
                Entry::Occupied(entry) => {
                    let reason = (self.duplicate)(entry.key());
                    return Err(de::Error::custom(reason));
                },
                Entry::Vacant(entry) => {
                    entry.insert((self.value)(map.next_value()?));
                },
            }
        }
        Ok(entries)
    }
}

/// Retain a parsed root generation even if a later syntax error aborts the diagnostic pass.
#[derive(Default)]
struct GenerationHint(Option<u64>);

impl<'de> de::Visitor<'de> for &mut GenerationHint {
    type Value = ();

    /// Only the root object can identify the published generation.
    fn expecting(
        &self,
        formatter: &mut std::fmt::Formatter<'_>,
    ) -> std::fmt::Result {
        formatter.write_str("a checkpoint object")
    }

    /// Skip malformed schema entries without mistaking a nested field for the generation.
    fn visit_map<M: de::MapAccess<'de>>(
        self,
        mut map: M,
    ) -> Result<(), M::Error> {
        while let Some(key) = map.next_key::<String>()? {
            if key == "generation" && self.0.is_none() {
                self.0 = Some(map.next_value()?);
            } else {
                map.next_value::<de::IgnoredAny>()?;
            }
        }
        Ok(())
    }
}

impl SaveError {
    /// Attach the publication and file to a cold-open failure without losing its error class.
    pub(super) fn at_checkpoint(
        self,
        checkpoint: Option<&Checkpoint>,
        path: &Path,
    ) -> Self {
        let generation = checkpoint.map_or_else(
            || "initial world".to_owned(),
            |checkpoint| format!("g{}", checkpoint.generation),
        );
        let location =
            format!("checkpoint.json ({generation}), {}", path.display());
        match self {
            Self::Io(error) => Self::Io(std::io::Error::new(
                error.kind(),
                format!("{location}: {error}"),
            )),
            Self::Json(error) => {
                Self::Json(de::Error::custom(format!("{location}: {error}")))
            },
            Self::Corrupt(reason) => {
                Self::Corrupt(format!("{location}: {reason}"))
            },
            error => error,
        }
    }
}

impl Checkpoint {
    /// Preserve player ID validation and reject duplicate IDs before pruning can use the map.
    fn read_players<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<BTreeMap<PlayerId, String>, D::Error> {
        deserializer.deserialize_map(UniqueEntries {
            duplicate: |id: &PlayerId| {
                format!("duplicate player ID {}", id.as_str())
            },
            value: std::convert::identity,
        })
    }

    /// Require both unique region paths and named digest fields on the original JSON stream.
    fn read_regions<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<RegionInventory>, D::Error> {
        // Serde's positional struct representation would omit both required names.
        #[derive(Deserialize)]
        #[serde(transparent)]
        struct Record(
            #[serde(deserialize_with = "super::level::named_record")]
            super::region::RegionDigest,
        );
        deserializer
            .deserialize_map(UniqueEntries {
                duplicate: |path| format!("duplicate region path {path}"),
                value: |record: Record| record.0,
            })
            .map(Some)
    }

    /// Recognize generation names consistently at recovery and cleanup boundaries.
    fn generation_number(name: &std::ffi::OsStr) -> Option<u64> {
        name.to_str()?.strip_prefix('g')?.parse().ok()
    }

    /// Validate every tree that a subsequent working-copy rebuild or prune could touch.
    fn inspect_trees(dir: &Path, initial: bool) -> Result<(), SaveError> {
        let checkpoints = dir.join("checkpoints");
        if initial && !Kind::Directory.present(&checkpoints)? {
            return Ok(());
        }
        let parent = Directory::open(&checkpoints)?;
        for name in parent.names()? {
            if let Some(generation) = Self::generation_number(&name) {
                if initial {
                    // A surviving generation might be committed, even after a lost manifest.
                    return Err(SaveError::Corrupt(format!(
                        "missing checkpoint.json with existing generation checkpoints/g{generation}"
                    )));
                }
                parent.child(&name)?.visit(true, None)?;
            } else if name == "working" {
                // Publication checks every entry while linking regions. Cold open and
                // rebuild preflight the same flat layout before removing anything.
                Kind::Directory.require(&checkpoints.join(name))?;
            } else {
                Kind::File.require(&checkpoints.join(name))?;
            }
        }
        Ok(())
    }

    /// Guard both cold opens and stale handles about to take their first writer lock.
    fn require_initial_world(dir: &Path) -> Result<(), SaveError> {
        Self::inspect_trees(dir, true)?;
        // Loose data can also be the source of the very first working copy.
        for name in [Level::FILE, EntitiesFile::FILE] {
            Kind::File.present(&dir.join(name))?;
        }
        let regions = dir.join("regions");
        if Kind::Directory.present(&regions)? {
            Directory::open(&regions)?.visit(false, None)?;
        }
        Ok(())
    }

    /// Validate all possible cleanup targets on a cold open, even unused working files.
    pub(super) fn open(dir: &Path) -> Result<Option<Self>, SaveError> {
        Kind::Directory
            .require(dir)
            .map_err(|error| error.at_checkpoint(None, dir))?;
        let checkpoint = Self::read(dir)?;
        if checkpoint.is_none() {
            // Reject an orphan generation before consulting a stale listing mirror.
            Self::require_initial_world(dir)
                .map_err(|error| error.at_checkpoint(None, dir))?;
        }
        let working = dir.join("checkpoints/working");
        if Kind::Directory.present(&working)? {
            Directory::open(&working)
                .and_then(|directory| directory.visit(false, None))
                .map_err(|error| {
                    error.at_checkpoint(checkpoint.as_ref(), &working)
                })?;
        }
        Ok(checkpoint)
    }

    /// Read the publication point independently of any in-progress candidate.
    fn read(dir: &Path) -> Result<Option<Self>, SaveError> {
        let manifest = dir.join("checkpoint.json");
        // Never read a manifest alias, including a dangling link to a discarded working file.
        if !Kind::File.present(&manifest).map_err(|error| {
            SaveError::Corrupt(format!(
                "checkpoint.json (generation unknown): {error}"
            ))
        })? {
            return Ok(None);
        }
        let bytes = read_regular(&manifest).map_err(|error| {
            SaveError::Corrupt(format!(
                "cannot read checkpoint.json (generation unknown): {error}"
            ))
        })?;
        let mut json = serde_json::Deserializer::from_slice(&bytes);
        // Require field names at the root as well as on every region record.
        #[derive(Deserialize)]
        #[serde(transparent)]
        struct Manifest(
            #[serde(deserialize_with = "super::level::named_record")]
            Checkpoint,
        );
        let Manifest(value) = serde_path_to_error::deserialize(&mut json)
            .map_err(|error| {
                // A schema error can precede the generation and a syntax error can follow
                // it. Keep only the diagnostic hint and always return the original failure.
                let mut hint = GenerationHint::default();
                let _ = serde_json::Deserializer::from_slice(&bytes)
                    .deserialize_map(&mut hint);
                let label = hint.0.map_or_else(
                    || "generation unknown".to_owned(),
                    |generation| format!("g{generation}"),
                );
                SaveError::Corrupt(format!(
                    "checkpoint.json ({label}): {error}"
                ))
            })?;
        // The streaming adapter, unlike from_slice, leaves the end check to its caller.
        json.end().map_err(|error| {
            SaveError::Json(error).at_checkpoint(Some(&value), &manifest)
        })?;
        value
            .validate_paths(dir)
            .map_err(|error| error.at_checkpoint(Some(&value), dir))?;
        Ok(Some(value))
    }

    /// Check canonical names and each referenced component before trusting any content.
    fn validate_paths(&self, dir: &Path) -> Result<(), SaveError> {
        let generation = self.generation;
        let prefix = format!("checkpoints/g{generation}");
        // A stale or unreferenced generation may alias the current one during pruning.
        Self::inspect_trees(dir, false)?;
        Kind::Directory.require(&dir.join(&prefix))?;
        for (name, path) in [
            (Level::FILE, &self.level),
            (EntitiesFile::FILE, &self.entities),
        ] {
            if *path != format!("{prefix}/{name}") {
                return Err(SaveError::Corrupt(format!(
                    "invalid {name} path {path}, expected {prefix}/{name}"
                )));
            }
            Kind::File.require(&dir.join(path))?;
        }
        // Check the files first so a stale mapping reports both paths even if its target is gone.
        self.validate_current_players(dir, &prefix)?;
        for (id, path) in &self.players {
            let player_generation = path
                .strip_prefix("checkpoints/g")
                .and_then(|p| p.split_once('/'))
                .and_then(|(g, _)| g.parse::<u64>().ok());
            if !player_generation.is_some_and(|g| {
                g <= generation
                    && *path
                        == format!(
                            "checkpoints/g{g}/players/{}.json",
                            id.as_str()
                        )
            }) {
                return Err(SaveError::Corrupt(format!(
                    "invalid path {path} for player {}",
                    id.as_str()
                )));
            }
            Kind::File.require(&dir.join(path))?;
        }
        if let Some(inventory) = &self.regions {
            let regions = format!("{prefix}/regions/");
            Kind::Directory.require(&dir.join(&prefix).join("regions"))?;
            for path in inventory.keys() {
                // Never probe an untrusted manifest path outside the checked region directory.
                if !path.strip_prefix(&regions).is_some_and(|name| {
                    name.ends_with(".region")
                        && !name.contains(['/', '\\', ':'])
                }) {
                    return Err(SaveError::Corrupt(format!(
                        "invalid region path {path}"
                    )));
                }
                Kind::File.require(&dir.join(path))?;
            }
        }
        Ok(())
    }

    /// Require the manifest to select every player record written by this generation.
    fn validate_current_players(
        &self,
        dir: &Path,
        prefix: &str,
    ) -> Result<(), SaveError> {
        let players = dir.join(prefix).join("players");
        if !Kind::Directory.present(&players)? {
            return Ok(());
        }
        // Only the current generation is exact. Older directories can still hold
        // previous snapshots for background readers alongside inherited records.
        for name in Directory::open(&players)?.names()? {
            let Some(id) = name
                .to_str()
                .and_then(|name| name.strip_suffix(".json"))
                .and_then(|raw| PlayerId::new(raw).ok())
            else {
                continue;
            };
            let current = format!("{prefix}/players/{}.json", id.as_str());
            let mapped = self.players.get(&id);
            if mapped != Some(&current) {
                // A hidden snapshot would be lost when pruning by manifest reachability.
                return Err(SaveError::Corrupt(format!(
                    "player {} has current record {current}, manifest path {}",
                    id.as_str(),
                    mapped.map_or("<unmapped>", String::as_str)
                )));
            }
        }
        Ok(())
    }

    /// Finds the directory containing this generation's immutable region links.
    pub(super) fn directory(&self, root: &Path) -> PathBuf {
        root.join(format!("checkpoints/g{}", self.generation))
    }

    /// Both the cold index and the last pre-rename check require an explicit inventory.
    fn inventory(&self) -> Result<&RegionInventory, SaveError> {
        self.regions.as_ref().ok_or_else(|| {
            SaveError::Corrupt(format!(
                "checkpoint.json for g{} is missing regions",
                self.generation
            ))
        })
    }

    /// Only a verified published inventory can distinguish lost edits from untouched terrain.
    pub(super) fn index_regions(
        &self,
        regions: &mut RegionStore,
    ) -> Result<HashSet<ChunkPos>, SaveError> {
        let inventory = self.inventory()?;
        regions
            .open_published(self.generation, inventory)
            .map_err(|error| {
                error.at_checkpoint(Some(self), Path::new("regions"))
            })
    }

    /// Reclaim only older generations, preserving the directories of every offline player.
    fn prune(
        &self,
        root: &Path,
        regions: &RegionStore,
    ) -> Result<(), SaveError> {
        let parent = Directory::open(&root.join("checkpoints"))?;
        let mut retained = HashSet::new();
        for path in self.players.values() {
            let path = root.join(path);
            // Retain the record, its players directory and the generation above it.
            retained.extend(path.ancestors().take(3).map(Path::to_owned));
        }
        let cleanup = Cleanup {
            keep: retained,
            regions: Some(regions),
        };
        for name in parent.names()? {
            if Self::generation_number(&name)
                .is_some_and(|g| g < self.generation)
            {
                parent.discard(&name, true, &cleanup)?;
            }
        }
        Ok(())
    }
}

/// The writer owns both the lock and any manifest visible before its durability was confirmed.
pub(super) struct CheckpointWriter {
    _lock: File,
    pending: Mutex<Option<Checkpoint>>,
}

impl WorldSave {
    /// Return the last confirmed generation, including one inherited before this session's first save.
    pub fn checkpoint_generation(&self) -> Option<u64> {
        self.checkpoint
            .as_ref()
            .map(|checkpoint| checkpoint.generation)
    }

    /// Isolates background region writes from the committed generation before simulation begins.
    pub fn enable_checkpoints(&mut self) -> Result<(), SaveError> {
        if self.regions.writer.is_some() {
            return Ok(());
        }
        Kind::Directory.require(&self.dir)?;
        // Do not create a lock or even a checkpoints directory for a dangling manifest.
        Kind::File.present(&self.dir.join("checkpoint.json"))?;
        let dir = self.dir.join("checkpoints");
        // A linked checkpoints parent would redirect both the lock and every deletion.
        if !Kind::Directory.present(&dir)? {
            fs::create_dir(&dir)?;
        }
        let parent = Directory::open(&dir)?;
        let lock = parent.lock()?;
        // A replaced inventory invalidates the verified index even at the same generation.
        if Checkpoint::read(&self.dir)?.as_ref() != self.checkpoint.as_deref() {
            return Err(SaveError::Corrupt(
                "checkpoint changed since opening world".into(),
            ));
        }
        // Another writer may have published and lost its manifest since this handle opened.
        if self.checkpoint.is_none() {
            Checkpoint::require_initial_world(&self.dir)?;
        }
        if Kind::Directory.present(&dir.join("working"))? {
            parent.discard("working".as_ref(), false, &Cleanup::default())?;
        }
        let working = parent.create("working".as_ref())?;
        let mut regions = self.regions.snapshot_into(&working)?;
        regions.writer = Some(CheckpointWriter {
            _lock: lock,
            pending: Mutex::default(),
        });
        // Registration remains lazy on read-only open. Never trust inherited hard links
        // until this writer has checked their contents with the active registry.
        #[cfg(unix)]
        if !self.saved.is_empty() {
            regions.verify_in_background(
                Arc::clone(&self.regions),
                Arc::clone(&self.registry),
            )?;
        }
        self.regions = Arc::new(regions);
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
            .map(|p| {
                Ok(serde_json::from_slice(&read_regular(&self.dir.join(p))?)?)
            })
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
        // Publish the same immutable manifest shape as background collection.
        self.checkpoint = Some(Arc::new(manifest));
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
        let mut writer = Publisher::from(&*self);
        let level = self.level.clone();
        let batch = std::mem::take(&mut self.requested);
        // Queue delay and disk work do not block the caller of an asynchronous checkpoint.
        let blocked = started.elapsed();
        self.writing = Some(bevy::tasks::IoTaskPool::get().spawn(async move {
            // Encode new edits and verify the snapshot against the same state names.
            writer.written =
                Self::write(&writer.regions, &writer.registry, batch);
            writer.publish_batch(&level, &entities, &players, blocked)
        }));
        Ok(())
    }
}

/// Snapshot inputs and live read failures shared by both publication paths.
#[derive(TypedBuilder)]
struct Publisher {
    dir: PathBuf,
    regions: Arc<RegionStore>,
    registry: Arc<BlockRegistry>,
    saved: Arc<HashSet<ChunkPos>>,
    // The ECS index predates this worker's writes. Keep their positions and owners together.
    #[builder(default)]
    written: super::Written,
    failed_reads: Arc<Mutex<HashSet<ChunkPos>>>,
    #[builder(default)]
    previous: Option<Arc<Checkpoint>>,
}

impl From<&WorldSave> for Publisher {
    /// Sharing the region store also holds the exclusive save lock until the job exits.
    fn from(save: &WorldSave) -> Self {
        // The dirty batch alone omits indexed slices that are retrying or out of view.
        Self::builder()
            .dir(save.dir.clone())
            .regions(Arc::clone(&save.regions))
            .registry(Arc::clone(&save.registry))
            .saved(Arc::clone(&save.saved))
            // Do not freeze failures at queue time while streaming can still report more.
            .failed_reads(Arc::clone(&save.failed_reads))
            // Avoid cloning the full inventory on the simulation thread for every autosave.
            .previous(save.checkpoint.as_ref().map(Arc::clone))
            .build()
    }
}

impl Publisher {
    /// Only an accepted generation may retire the batch's loaded and cached snapshots.
    fn publish_batch(
        self,
        level: &Level,
        entities: &[u8],
        players: &BTreeMap<PlayerId, Vec<u8>>,
        blocked: std::time::Duration,
    ) -> CompletedWrite {
        if !self.written.iter().all(|(_, ok)| *ok) {
            return CompletedWrite::Rejected(self.written);
        }
        match self.publish(level, entities, players) {
            Ok((manifest, finished)) => {
                // Never prune before sync. Until collection the simulation may still
                // read the preceding manifest and any players inherited by it.
                if let Some(previous) = &self.previous {
                    self.prune(previous);
                }
                tracing::info!(
                    "published background checkpoint {}",
                    manifest.generation
                );
                CompletedWrite::Published(
                    self.written,
                    manifest,
                    CheckpointTiming {
                        finished,
                        blocked,
                        background: true,
                    },
                )
            },
            Err(error) => {
                tracing::error!(
                    "cannot publish background checkpoint: {}",
                    error
                );
                CompletedWrite::Rejected(self.written)
            },
        }
    }

    /// Remove unreachable generations only after readers have switched manifests.
    fn prune(&self, manifest: &Checkpoint) {
        if let Err(error) = manifest.prune(&self.dir, &self.regions) {
            tracing::warn!(
                "cannot prune checkpoint {}: {}",
                manifest.generation,
                error
            );
        }
    }

    /// Stage a complete edit index before any player or world data can be published.
    fn stage_regions(
        &self,
        dir: &Directory,
        generation: u64,
    ) -> Result<(RegionStore, RegionInventory), SaveError> {
        // Validate the exact links that would become authoritative. A successful write
        // (even an empty one) says nothing about inherited working files or their slots.
        let regions = dir.create("regions".as_ref())?;
        let candidate = self.regions.snapshot_into(&regions)?;
        let codec = ChunkCodec {
            registry: &self.registry,
        };
        // The candidate alone holds reusable proofs until its publication succeeds.
        let (staged, inventory) =
            candidate.verify_candidate(codec, generation)?;
        // The publisher rejects partial batches before staging. Require both the old
        // index and every newly written position without cloning the whole world index.
        let batch: HashSet<_> =
            self.written.iter().map(|((pos, ..), _)| *pos).collect();
        if let Some(pos) = self
            .saved
            .iter()
            .chain(&batch)
            .find(|pos| !staged.contains(pos))
        {
            return Err(SaveError::Corrupt(format!(
                "checkpoint {generation} is missing saved edit {:?}",
                pos.0
            )));
        }
        // An edit found only on disk would otherwise take effect only after a restart.
        if let Some(pos) = staged
            .difference(&self.saved)
            .find(|pos| !batch.contains(pos))
        {
            return Err(SaveError::Corrupt(format!(
                "checkpoint g{generation} has an unregistered edit {:?}",
                pos.0
            )));
        }
        Ok((candidate, inventory))
    }

    /// Serialize new failure reports with the final check and atomic manifest switch.
    fn publish_manifest(
        &self,
        root: &Directory,
        manifest: Checkpoint,
        candidate: &RegionStore,
        pending: &mut Option<Checkpoint>,
    ) -> Result<(Checkpoint, SystemTime), SaveError> {
        let bytes = serde_json::to_vec_pretty(&manifest)?;
        let codec = ChunkCodec {
            registry: &self.registry,
        };
        // Healthy reads never take this lock. Keep it through rename so a newly
        // reported failure cannot slip between verification and publication.
        let mut failed = self
            .failed_reads
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for &pos in failed.iter() {
            candidate.read_edit(pos, &codec).map_err(|error| {
                SaveError::Corrupt(format!(
                    "checkpoint {} cannot verify saved edit {:?}: {error}",
                    manifest.generation, pos.0
                ))
            })?;
        }
        // An external edit can also arrive after staging without a live reader.
        candidate
            .confirm_candidate(manifest.generation, manifest.inventory()?)?;
        root.replace("checkpoint.json", &bytes)?;
        // Rename makes the new generation visible. It is unsafe to recycle either
        // generation until the directory entry is durable, even on a subsequent retry.
        let finished = SystemTime::now();
        if let Err(error) = root.sync() {
            let generation = manifest.generation;
            *pending = Some(manifest);
            return Err(std::io::Error::new(error.kind(), format!(
                "checkpoint.json g{generation} is visible but directory sync failed at {}: {error}. Previous generation retained.",
                root.path.display()
            )).into());
        }
        *pending = None;
        failed.clear();
        Ok((manifest, finished))
    }

    /// Write the whole generation before allowing its name into the root manifest.
    fn stage(
        &self,
        staging: &Directory,
        manifest: &mut Checkpoint,
        metadata: &[u8],
        entities: &[u8],
        players: &BTreeMap<PlayerId, Vec<u8>>,
    ) -> Result<RegionStore, SaveError> {
        let generation = manifest.generation;
        let (candidate, inventory) = self.stage_regions(staging, generation)?;
        manifest.regions = Some(inventory);
        let player_dir = staging.create("players".as_ref())?;
        staging.replace(Level::FILE, metadata)?;
        staging.replace(EntitiesFile::FILE, entities)?;
        for (id, bytes) in players {
            let name = format!("{}.json", id.as_str());
            player_dir.replace(&name, bytes)?;
            manifest.players.insert(
                id.clone(),
                format!("checkpoints/g{generation}/players/{name}"),
            );
        }
        player_dir.sync()?;
        staging.sync()?;
        Ok(candidate)
    }

    /// Reserve no existing directory for reuse. Even an abandoned successor must survive
    /// a refused publication, and can be pruned only after a later durable replacement.
    fn next_generation(
        &self,
        previous: Option<&Checkpoint>,
    ) -> Result<u64, SaveError> {
        if Checkpoint::read(&self.dir)?.as_ref() != previous {
            return Err(SaveError::Corrupt(
                "checkpoint.json changed before staging".into(),
            ));
        }
        if previous.is_none() {
            Checkpoint::require_initial_world(&self.dir)?;
        }
        let mut generation =
            previous.map_or(0, |checkpoint| checkpoint.generation);
        loop {
            generation = generation.checked_add(1).ok_or_else(|| {
                SaveError::Corrupt("checkpoint generation exhausted".into())
            })?;
            if !Kind::Directory
                .present(&self.dir.join(format!("checkpoints/g{generation}")))?
            {
                return Ok(generation);
            }
        }
    }

    /// Link stable region files and atomically replace the root manifest last.
    fn publish(
        &self,
        level: &Level,
        entities_json: &[u8],
        players: &BTreeMap<PlayerId, Vec<u8>>,
    ) -> Result<(Checkpoint, SystemTime), SaveError> {
        let writer = self.regions.writer.as_ref().ok_or_else(|| {
            std::io::Error::other("checkpoint writer unavailable")
        })?;
        // A failed sync keeps the last confirmed ECS generation for error reporting,
        // but the next candidate must advance beyond the already visible manifest.
        let mut pending = writer
            .pending
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let previous = pending.as_ref().or(self.previous.as_deref());
        let generation = self.next_generation(previous)?;
        // Detect a denied directory open before replacing any user-visible files.
        let root = Directory::open(&self.dir).map_err(|error| {
            std::io::Error::other(format!(
                "cannot open {} for checkpoint.json g{generation} directory sync: {error}",
                self.dir.display()
            ))
        })?;
        let prefix = format!("checkpoints/g{generation}");
        let mut manifest = Checkpoint::builder()
            .generation(generation)
            .level(format!("{prefix}/{}", Level::FILE))
            .entities(format!("{prefix}/{}", EntitiesFile::FILE))
            .players(previous.map(|c| c.players.clone()).unwrap_or_default())
            .build();
        let metadata = serde_json::to_vec_pretty(level)?;
        let parent = root.child("checkpoints".as_ref())?;
        let name = format!("g{generation}");
        // mkdirat must also refuse a racing entry after the free-name check.
        let staging = parent.create(name.as_ref())?;
        let result = self
            .stage(&staging, &mut manifest, &metadata, entities_json, players)
            .and_then(|candidate| {
                parent.sync()?;
                let published = self.publish_manifest(
                    &root,
                    manifest,
                    &candidate,
                    &mut pending,
                )?;
                self.regions.accept(candidate);
                Ok(published)
            });
        // A rejected candidate owns its private directory. A visible but unsynced
        // manifest still references it, so only pre-rename failures may discard it.
        let published = result.inspect_err(|_| {
            if pending.as_ref().is_none_or(|c| c.generation != generation)
                && let Err(error) =
                    parent.discard(name.as_ref(), true, &Cleanup::default())
            {
                tracing::warn!(
                    "cannot remove rejected checkpoint g{}: {}",
                    generation,
                    error
                );
            }
        })?;
        if let Err(error) = root.replace(Level::FILE, &metadata) {
            tracing::warn!(
                "cannot refresh world listing after checkpoint {}: {}",
                generation,
                error
            );
        }
        Ok(published)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::save::RegionPos;
    use voxel_block::{BlockId, RegistryBuilder};
    use voxel_chunk::Chunk;

    /// Use the same minimal pack for real compression and publication in the disk fault tests.
    fn air_registry() -> BlockRegistry {
        RegistryBuilder::builder()
            .data(&BTreeMap::new())
            .states(&BTreeMap::new())
            .tags(&BTreeMap::new())
            .models(&Default::default())
            .textures(&Default::default())
            .build()
            .build()
            .expect("air registry")
    }

    /// O_PATH allows relative renames but fails fsync, unlike a preflight permission denial.
    #[cfg(target_os = "linux")]
    #[test]
    fn renamed_unsynced_manifest_is_never_recycled_by_a_retry() {
        use rustix::fs::{Mode, OFlags, open};
        let dir = std::env::temp_dir()
            .join(format!("vh-pending-sync-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let registry = Arc::new(air_registry());
        let level = Level::builder().name("Pending".into()).seed(5).build();
        let entities = serde_json::to_vec(&EntitiesFile::default()).unwrap();
        let mut save =
            WorldSave::create(dir.clone(), &level, Arc::clone(&registry))
                .unwrap();
        assert_eq!(
            save.commit_checkpoint(&level, &entities, &BTreeMap::new())
                .unwrap(),
            1
        );
        let first = dir.join("checkpoints/g1/level.json");
        let original = fs::read(&first).unwrap();
        let players = BTreeMap::from([(PlayerId::local(), b"2".to_vec())]);
        let root = Directory {
            path: dir.clone(),
            handle: File::from(
                open(
                    &dir,
                    OFlags::PATH | OFlags::DIRECTORY | OFlags::CLOEXEC,
                    Mode::empty(),
                )
                .unwrap(),
            ),
        };
        let publisher = Publisher::from(&save);
        let parent = root.child("checkpoints".as_ref()).unwrap();
        let staging = parent.create("g2".as_ref()).unwrap();
        let mut manifest = Checkpoint::builder()
            .generation(2)
            .level("checkpoints/g2/level.json".into())
            .entities("checkpoints/g2/entities.json".into())
            .players(BTreeMap::new())
            .build();
        let candidate = publisher
            .stage(&staging, &mut manifest, &original, &entities, &players)
            .unwrap();
        let mut pending = save
            .regions
            .writer
            .as_ref()
            .unwrap()
            .pending
            .lock()
            .unwrap();
        let error = publisher
            .publish_manifest(&root, manifest, &candidate, &mut pending)
            .err()
            .expect("O_PATH cannot fsync")
            .to_string();
        assert!(error.contains("sync") && error.contains("g2"), "{error}");
        drop(pending);
        assert_eq!(save.checkpoint_generation(), Some(1));
        let visible = fs::read(dir.join("checkpoint.json")).unwrap();
        let reopened =
            WorldSave::open(dir.clone(), Arc::clone(&registry)).unwrap();
        assert_eq!(reopened.checkpoint_generation(), Some(2));
        assert_eq!(
            reopened
                .read_player_checkpoint::<u8>(&PlayerId::local())
                .unwrap(),
            Some(2)
        );
        // A second, pre-rename failure cannot reclaim either possible crash-recovery state.
        let blocker = dir.join("checkpoint.json.tmp");
        fs::create_dir(&blocker).unwrap();
        save.commit_checkpoint(&level, &entities, &BTreeMap::new())
            .expect_err("blocked retry");
        assert_eq!(fs::read(&first).unwrap(), original);
        assert_eq!(fs::read(dir.join("checkpoint.json")).unwrap(), visible);
        assert_eq!(
            fs::read(dir.join("checkpoints/g2/players/local.json")).unwrap(),
            b"2"
        );
        fs::remove_dir(blocker).unwrap();
        assert_eq!(
            save.commit_checkpoint(&level, &entities, &BTreeMap::new())
                .unwrap(),
            3
        );
        assert!(!first.exists());
        let reopened = WorldSave::open(dir.clone(), registry).unwrap();
        assert_eq!(
            reopened
                .read_player_checkpoint::<u8>(&PlayerId::local())
                .unwrap(),
            Some(2)
        );
        fs::remove_dir_all(dir).unwrap();
    }

    /// Uncached candidates must hash and decode even physically reordered slots in one read.
    #[cfg(target_os = "linux")]
    #[test]
    fn uncached_candidate_reads_each_packed_byte_once() {
        let dir = std::env::temp_dir()
            .join(format!("vh-candidate-reads-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let registry = air_registry();
        let codec = ChunkCodec {
            registry: &registry,
        };
        let blob = codec.encode(&Chunk::Uniform(BlockId::AIR)).unwrap();
        let mut bytes = b"VHRG\x01\x00\x00\x02".to_vec();
        for index in 0..512u16 {
            bytes.extend((511 - index).to_le_bytes());
            bytes.extend(
                (5128 + u32::from(index) * blob.len() as u32).to_le_bytes(),
            );
            bytes.extend((blob.len() as u32).to_le_bytes());
        }
        bytes.extend(blob.repeat(512));
        fs::write(dir.join("0.0.0.region"), &bytes).unwrap();
        // No writer digest or prior decode is available, just like the portable fallback.
        let candidate = RegionStore::new(dir.clone());
        let reads = || {
            fs::read_to_string("/proc/thread-self/io")
                .unwrap()
                .lines()
                .find_map(|line| line.strip_prefix("rchar: "))
                .unwrap()
                .parse::<u64>()
                .unwrap()
        };
        let before = reads();
        let (staged, inventory) = candidate.verify_candidate(codec, 1).unwrap();
        let read = reads() - before;
        fs::remove_dir_all(dir).unwrap();
        assert_eq!(staged.len(), 512);
        let record = serde_json::to_value(inventory).unwrap();
        assert_eq!(
            record["checkpoints/g1/regions/0.0.0.region"]["blake3"],
            blake3::hash(&bytes).to_hex().to_string()
        );
        eprintln!(
            "uncached candidate {} bytes, {read} logical read bytes",
            bytes.len()
        );
        // Only the small /proc accounting record should be additional to the region bytes.
        assert!(
            read <= bytes.len() as u64 + 512,
            "read {read} bytes for a {} byte candidate",
            bytes.len()
        );
    }

    /// Lose the writer's new file or only its new slots before the candidate links are created.
    fn reject_lost_batch(existing: bool) {
        use crate::{ChunkCoord, ChunkData, EditedChunks, SaveWorld, Unsaved};
        use bevy::{ecs::system::RunSystemOnce, prelude::*, tasks::block_on};

        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .init_resource::<EditedChunks>()
            .add_observer(WorldSave::save);
        let dir = std::env::temp_dir()
            .join(format!("vh-batch-{existing}-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let registry = Arc::new(air_registry());
        let chunk = Arc::new(Chunk::Uniform(BlockId::AIR));
        let old = ChunkPos::default();
        let loaded = ChunkPos(IVec3::X);
        let cached = ChunkPos(IVec3::Z);
        if existing {
            let blob = ChunkCodec {
                registry: &registry,
            }
            .encode(&chunk)
            .unwrap();
            RegionStore::new(dir.join("regions"))
                .write(
                    old.into(),
                    &BTreeMap::from([(RegionPos::slot(old), blob)]),
                )
                .unwrap();
        }
        let level = Level::builder().name("Batch".into()).seed(1).build();
        let entities = serde_json::to_vec(&EntitiesFile::default()).unwrap();
        let mut save =
            WorldSave::create(dir.clone(), &level, Arc::clone(&registry))
                .unwrap();
        assert_eq!(
            save.commit_checkpoint(&level, &entities, &default())
                .unwrap(),
            1
        );
        let manifest = dir.join("checkpoint.json");
        let before = fs::read(&manifest).unwrap();
        let timing = save.last_checkpoint();
        let world = app.world_mut();
        let entity = world
            .spawn((ChunkCoord(loaded), ChunkData(Arc::clone(&chunk)), Unsaved))
            .id();
        world
            .resource_mut::<EditedChunks>()
            .0
            .insert(cached, Arc::clone(&chunk));
        world.insert_resource(save);
        world.trigger(SaveWorld { wait: false });
        world.flush();
        let collect = |world: &mut World, result| {
            world
                .run_system_once_with(
                    |In(result): In<CompletedWrite>,
                     mut save: ResMut<'_, WorldSave>,
                     mut cache: ResMut<'_, EditedChunks>,
                     query: Query<'_, '_, &ChunkData>,
                     mut commands: Commands<'_, '_>| {
                        save.finish(result, &mut cache, &query, &mut commands);
                    },
                    result,
                )
                .unwrap();
            world.flush();
        };
        let result = {
            let mut save = world.resource_mut::<WorldSave>();
            let mut writer = Publisher::from(&*save);
            let batch = std::mem::take(&mut save.requested);
            writer.written =
                WorldSave::write(&writer.regions, &registry, batch);
            assert_eq!(writer.written.len(), 2);
            assert!(writer.written.iter().all(|(_, ok)| *ok));
            // Inject exactly between write() and publish_batch(), without a scheduling race.
            let path = dir.join("checkpoints/working/0.0.0.region");
            fs::remove_file(&path).unwrap();
            if existing {
                fs::hard_link(
                    dir.join("checkpoints/g1/regions/0.0.0.region"),
                    path,
                )
                .unwrap();
            }
            writer.publish_batch(&level, &entities, &default(), default())
        };
        collect(world, result);
        assert_eq!(fs::read(&manifest).unwrap(), before);
        assert_eq!(world.resource::<WorldSave>().last_checkpoint(), timing);
        assert!(world.get::<Unsaved>(entity).is_some());
        assert!(world.resource::<EditedChunks>().0.contains_key(&cached));

        // A real retry has to reconstruct both slots from their surviving dirty owners.
        world.trigger(SaveWorld { wait: false });
        world.flush();
        let task = {
            let mut save = world.resource_mut::<WorldSave>();
            save.queue_checkpoint(entities, default()).unwrap();
            save.writing.take().unwrap()
        };
        collect(world, block_on(task));
        assert!(
            world
                .resource::<WorldSave>()
                .last_checkpoint()
                .unwrap()
                .background
        );
        assert!(world.get::<Unsaved>(entity).is_none());
        assert!(world.resource::<EditedChunks>().0.is_empty());
        drop(app);
        let reopened = WorldSave::open(dir.clone(), registry).unwrap();
        assert_eq!(reopened.checkpoint.as_ref().unwrap().generation, 2);
        assert_eq!(reopened.has(old), existing);
        for pos in [loaded, cached] {
            assert!(reopened.has(pos));
            assert_eq!(reopened.chunk_reader(pos)().unwrap(), *chunk);
        }
        fs::remove_dir_all(dir).unwrap();
    }

    /// A first edit in a new region is required even though g1 had no entry for it.
    #[test]
    fn background_batch_rejects_vanished_new_file() {
        reject_lost_batch(false);
    }

    /// Keeping all inherited slots cannot excuse losing new slots from the same region.
    #[test]
    fn background_batch_rejects_missing_new_slots() {
        reject_lost_batch(true);
    }

    /// A late streaming failure guards the staged link even after working is repaired.
    #[test]
    fn late_read_failure_checks_the_staged_link() {
        reject_late_change(true);
    }

    /// A staged file can be changed without any streaming request reporting the damage.
    #[cfg(unix)]
    #[test]
    fn unreported_staged_rewrite_cannot_publish_a_stale_digest() {
        reject_late_change(false);
    }

    /// Inject a same-length external write between the registry check and the rename.
    fn reject_late_change(report: bool) {
        let dir = std::env::temp_dir()
            .join(format!("voxel-late-read-{report}-{}", std::process::id()));
        fs::create_dir(&dir).expect("private world");
        let registry = air_registry();
        let pos = ChunkPos::default();
        let chunk = Chunk::Uniform(BlockId::AIR);
        let blob = ChunkCodec {
            registry: &registry,
        }
        .encode(&chunk)
        .expect("staging fixture");
        let slots = BTreeMap::from([(RegionPos::slot(pos), blob)]);
        RegionStore::new(dir.join("regions"))
            .write(pos.into(), &slots)
            .expect("staging fixture");
        let level = Level::builder().name("Late read".into()).seed(1).build();
        let mut save =
            WorldSave::create(dir.clone(), &level, Arc::new(registry))
                .expect("staging fixture");
        save.enable_checkpoints().expect("staging fixture");
        let writer = Publisher::from(&save);
        // Use the real candidate inventory when injecting the late reader failure.
        let parent =
            Directory::open(&dir.join("checkpoints")).expect("staging fixture");
        let staging = parent.create("g1".as_ref()).expect("staging fixture");
        let (candidate, inventory) =
            writer.stage_regions(&staging, 1).expect("staging fixture");
        let manifest = Checkpoint::builder()
            .generation(1)
            .level("checkpoints/g1/level.json".into())
            .entities("checkpoints/g1/entities.json".into())
            .players(BTreeMap::new())
            .regions(inventory)
            .build();

        // Both links passed staging. Damage the shared inode, then detach only working/.
        let path = dir.join("checkpoints/working/0.0.0.region");
        let mut bytes = fs::read(&path).expect("candidate");
        let modified = path
            .metadata()
            .expect("metadata")
            .modified()
            .expect("mtime");
        *bytes.last_mut().expect("zlib checksum") ^= 1;
        fs::write(&path, &bytes).expect("damage compressed data");
        if report {
            assert!(matches!(
                save.chunk_reader(pos)(),
                Err(SaveError::Corrupt(_))
            ));
            save.regions
                .write(pos.into(), &slots)
                .expect("repair working");
            assert_eq!(save.chunk_reader(pos)().expect("repaired"), chunk);
        } else {
            File::options()
                .write(true)
                .open(&path)
                .expect("open staged link")
                .set_modified(modified)
                .expect("restore mtime");
        }
        assert!(matches!(
            writer.publish_manifest(
                &Directory::open(&dir).expect("staging fixture"),
                manifest,
                &candidate,
                &mut None
            ),
            Err(SaveError::Corrupt(_))
        ));
        assert!(Checkpoint::read(&dir).expect("manifest").is_none());
        assert_eq!(
            fs::read(staging.path.join("regions/0.0.0.region"))
                .expect("rejected bytes"),
            bytes
        );
        drop((writer, save));
        fs::remove_dir_all(dir).expect("staging fixture");
    }
}
