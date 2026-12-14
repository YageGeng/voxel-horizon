//! The folder of saved worlds: listing, naming new world folders and deleting them.

use std::path::{Path, PathBuf};

use bevy::prelude::*;

use super::{Level, SaveError};

/// The folder holding every saved world, one folder each.
#[derive(Clone, Debug, Resource)]
pub struct SaveRoot(pub PathBuf);

impl SaveRoot {
    /// Shared content cache inside this save root.
    pub const YSM_CACHE: &str = "ysm_cache";

    /// Reserve the shared model cache regardless of the files inside it.
    fn is_model_cache(&self, dir: &Path) -> bool {
        dir == self.0.join(Self::YSM_CACHE)
    }

    /// Characters the vanilla game's world folders replace, unsafe on some file system.
    const RESERVED: &[char] = &['/', '\\', ':', '*', '?', '"', '<', '>', '|'];

    /// `voxel-horizon/worlds` in the user's data folder.
    #[must_use]
    pub fn platform() -> Option<Self> {
        Some(Self(Self::data_dir()?.join("worlds")))
    }

    /// `voxel-horizon/models` in the user's data folder, beside the worlds: where player
    /// models are installed.
    #[must_use]
    pub fn models_dir() -> Option<PathBuf> {
        Some(Self::data_dir()?.join("models"))
    }

    /// The game's folder in the user's data folder: `$XDG_DATA_HOME`, else
    /// `~/.local/share`, on Linux, and Bevy's preferences folder elsewhere.
    fn data_dir() -> Option<PathBuf> {
        let data = if cfg!(target_os = "linux") {
            std::env::var_os("XDG_DATA_HOME")
                .filter(|dir| !dir.is_empty())
                .map(PathBuf::from)
                .or_else(|| {
                    std::env::home_dir().map(|home| home.join(".local/share"))
                })
        } else {
            bevy::platform::dirs::preferences_dir()
        };
        Some(data?.join("voxel-horizon"))
    }

    /// Every world folder with its description, or why it cannot be read: readable worlds
    /// by last play, newest first, then the unreadable ones by folder name.
    #[must_use]
    pub fn worlds(&self) -> Vec<(PathBuf, Result<Level, SaveError>)> {
        let Ok(entries) = std::fs::read_dir(&self.0) else {
            return Vec::new();
        };
        let mut worlds: Vec<_> = entries
            .filter_map(|entry| {
                let path = entry.ok()?.path();
                (path.is_dir() && !self.is_model_cache(&path)).then(|| {
                    let level = Level::read(&path);
                    (path, level)
                })
            })
            .collect();
        worlds.sort_by(|(a, x), (b, y)| match (x, y) {
            (Ok(x), Ok(y)) => y.last_played.cmp(&x.last_played),
            (Ok(_), Err(_)) => std::cmp::Ordering::Less,
            (Err(_), Ok(_)) => std::cmp::Ordering::Greater,
            (Err(_), Err(_)) => a.cmp(b),
        });
        worlds
    }

    /// An unused folder for a world called `name`: the name without reserved and control
    /// characters, followed by ` (2)`, ` (3)` and so on when taken, like vanilla.
    #[must_use]
    pub fn new_folder(&self, name: &str) -> PathBuf {
        let clean: String = name
            .chars()
            .map(|c| {
                if c.is_control() || Self::RESERVED.contains(&c) {
                    '_'
                } else {
                    c
                }
            })
            .collect();
        // Dots alone would name the folder itself or its parent.
        let clean = match clean.trim() {
            "" | "." | ".." => "world",
            clean => clean,
        };
        let mut folder = self.0.join(clean);
        let mut number = 2;
        // Reserve the cache name even before the first multiplayer download.
        while self.is_model_cache(&folder) || folder.exists() {
            folder = self.0.join(format!("{clean} ({number})"));
            number += 1;
        }
        folder
    }

    /// Deletes the world in `dir`, which must be one of this root's world folders.
    ///
    /// # Errors
    /// [`SaveError`] when `dir` lies elsewhere or cannot be removed.
    pub fn delete(&self, dir: &Path) -> Result<(), SaveError> {
        if dir.parent() != Some(self.0.as_path()) || self.is_model_cache(dir) {
            return Err(SaveError::Corrupt(format!(
                "{} is not a world of {}",
                dir.display(),
                self.0.display()
            )));
        }
        std::fs::remove_dir_all(dir)?;
        tracing::info!("deleted world {}", dir.display());
        Ok(())
    }
}

impl Level {
    /// Accept either signed Horizon seeds or unsigned seeds with the same 32 bits.
    pub fn numeric_seed(text: &str) -> Result<i32, std::num::ParseIntError> {
        text.parse()
            .or_else(|_signed| text.parse::<u32>().map(u32::cast_signed))
    }

    /// Vanilla seed from the create screen's text: a random seed when blank, the number
    /// itself when it is one, and otherwise the text's `String.hashCode`.
    #[must_use]
    pub fn parse_seed(text: &str) -> i32 {
        let text = text.trim();
        if text.is_empty() {
            use std::hash::BuildHasher;
            let random = std::hash::RandomState::new().hash_one(Self::now());
            // Any 32 bits of the random hash make a seed.
            return random as i32;
        }
        // Never hash a valid upstream seed just because its sign bit is set.
        Self::numeric_seed(text).unwrap_or_else(|_e| {
            text.encode_utf16().fold(0_i32, |hash, unit| {
                hash.wrapping_mul(31).wrapping_add(i32::from(unit))
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Numbers stay themselves; other text hashes like vanilla `String.hashCode`.
    #[test]
    fn seeds_follow_vanilla() {
        assert_eq!(Level::parse_seed(" 42 "), 42);
        assert_eq!(Level::parse_seed("-7"), -7);
        assert_eq!(
            Level::parse_seed("3582734543").cast_unsigned(),
            3_582_734_543
        );
        assert_eq!(Level::parse_seed("4294967295"), -1);
        assert_eq!(Level::parse_seed("hello"), 99_162_322);
        assert_eq!(
            Level::parse_seed("Glacier"),
            "Glacier".encode_utf16().fold(0_i32, |h, u| h
                .wrapping_mul(31)
                .wrapping_add(i32::from(u)))
        );
    }

    /// Folder names drop reserved characters and number duplicates; deleting stays inside
    /// the root; the list puts the latest world first.
    #[test]
    fn worlds_are_named_listed_and_deleted() {
        let root = SaveRoot(
            std::env::temp_dir()
                .join(format!("voxel-root-test-{}", std::process::id())),
        );
        let _ = std::fs::remove_dir_all(&root.0);
        assert_eq!(root.new_folder("a/b:c"), root.0.join("a_b_c"));
        assert_eq!(root.new_folder(" .. "), root.0.join("world"));
        let write = |name: &str, last_played| {
            let dir = root.new_folder(name);
            std::fs::create_dir_all(&dir).unwrap();
            let level = Level::builder()
                .name(name.into())
                .seed(1)
                .last_played(last_played)
                .build();
            std::fs::write(
                dir.join(Level::FILE),
                serde_json::to_vec(&level).unwrap(),
            )
            .unwrap();
            dir
        };
        std::fs::create_dir_all(root.0.join(SaveRoot::YSM_CACHE))
            .expect("cache");
        assert_eq!(
            root.new_folder(SaveRoot::YSM_CACHE),
            root.0.join("ysm_cache (2)")
        );
        // Cache contents must never turn the directory into a deletable world.
        std::fs::write(
            root.0.join(SaveRoot::YSM_CACHE).join(Level::FILE),
            "{}",
        )
        .unwrap();
        root.delete(&root.0.join(SaveRoot::YSM_CACHE))
            .expect_err("cache is not a world");
        let old = write("Home", 10);
        let new = write("Home", 20);
        assert_eq!(new, root.0.join("Home (2)"));
        std::fs::create_dir_all(root.0.join("broken")).unwrap();
        let listed: Vec<_> =
            root.worlds().into_iter().map(|(dir, _)| dir).collect();
        assert_eq!(listed, [new.clone(), old, root.0.join("broken")]);
        assert!(root.delete(&root.0).is_err());
        root.delete(&new).unwrap();
        assert!(!new.exists());
        std::fs::remove_dir_all(&root.0).unwrap();
    }
}
