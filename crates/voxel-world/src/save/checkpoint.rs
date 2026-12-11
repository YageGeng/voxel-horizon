//! Durable publication of a generation and copy-on-write player and region snapshots.

use std::{
    collections::{BTreeMap, HashSet},
    fs::{self, File},
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use typed_builder::TypedBuilder;
use voxel_state::PlayerId;

use super::{Level, RegionStore, SaveError, WorldSave, replace_file};

#[derive(Deserialize, Serialize, TypedBuilder)]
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
        if value.level != format!("{prefix}/level.json")
            || value.entities != format!("{prefix}/entities.json")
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
        // A checkpoint may only link a stable set of region files after the chunk barrier.
        if self.writing.is_some() || !self.requested.is_empty() {
            return Err(
                std::io::Error::other("chunk writes still pending").into()
            );
        }
        self.enable_checkpoints()?;
        let previous = self.checkpoint.as_ref();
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
        replace_file(&dir.join("entities.json"), entities_json)?;
        let mut paths = previous.map(|c| c.players.clone()).unwrap_or_default();
        for (id, bytes) in players {
            let path = format!("{prefix}/players/{}.json", id.as_str());
            replace_file(&self.dir.join(&path), bytes)?;
            paths.insert(id.clone(), path);
        }
        self.regions.snapshot_into(&dir.join("regions"))?;
        let manifest = Checkpoint::builder()
            .generation(generation)
            .level(format!("{prefix}/level.json"))
            .entities(format!("{prefix}/entities.json"))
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
        self.checkpoint = Some(manifest);
        self.level.clone_from(level);
        File::open(&self.dir)?.sync_all()?;
        if let Err(error) = replace_file(&self.dir.join(Level::FILE), &metadata)
        {
            tracing::warn!(
                "cannot refresh world listing after checkpoint {}: {}",
                generation,
                error
            );
        }
        if let Some(manifest) = &self.checkpoint
            && let Err(error) = manifest.prune(&self.dir)
        {
            tracing::warn!("cannot prune checkpoint {}: {}", generation, error);
        }
        Ok(generation)
    }
}
