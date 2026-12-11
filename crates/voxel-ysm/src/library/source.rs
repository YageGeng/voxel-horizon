//! Reading a model's files out of its folder or zip.

use std::collections::HashMap;
use std::fs::File;
use std::io::{BufReader, Read as _};
use std::path::{Component, Path, PathBuf};

use zip::ZipArchive;

use super::{LibraryError, MANIFEST, MAX_UNPACKED};

/// An open model zip.
pub(super) type Zip = ZipArchive<BufReader<File>>;

/// Where a model's files are.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    /// A folder holding `ysm.json`.
    Folder(PathBuf),
    /// A zip, with the model rooted at `root` inside it.
    Zip {
        /// The zip file.
        archive: PathBuf,
        /// The model root's prefix inside the zip: empty, or ending in `/`.
        root: String,
    },
}

impl Source {
    /// Reads the files `names` lists, keyed by those names (relative to the model root).
    /// Names that climb out of the model are refused, and so is a zip that would unpack to
    /// more than [`MAX_UNPACKED`] bytes.
    pub fn read(
        &self,
        names: &[String],
    ) -> Result<HashMap<String, Vec<u8>>, LibraryError> {
        match self {
            Self::Folder(root) => names
                .iter()
                .map(|name| {
                    let bytes = if Self::inside(name) {
                        std::fs::read(root.join(name))
                    } else {
                        Err(std::io::ErrorKind::InvalidInput.into())
                    };
                    let bytes = bytes.map_err(|source| LibraryError::Io {
                        file: name.clone(),
                        source,
                    })?;
                    Ok((name.clone(), bytes))
                })
                .collect(),
            Self::Zip { archive, root } => {
                Self::read_zip(&mut Self::open(archive)?, root, names)
            },
        }
    }

    /// Reads the files `names` lists below `root` in the open `zip`, keyed by those names,
    /// refusing to unpack more than [`MAX_UNPACKED`] bytes in all.
    pub(super) fn read_zip(
        zip: &mut Zip,
        root: &str,
        names: &[String],
    ) -> Result<HashMap<String, Vec<u8>>, LibraryError> {
        let mut budget = MAX_UNPACKED;
        names
            .iter()
            .map(|name| {
                let mut file = zip.by_name(&format!("{root}{name}")).map_err(
                    |source| LibraryError::Zip {
                        file: name.clone(),
                        source,
                    },
                )?;
                // The declared size refuses a bomb before unpacking it; the capped read
                // catches an entry that lies about its size.
                if file.size() > budget {
                    return Err(LibraryError::TooLarge);
                }
                let mut bytes = Vec::new();
                (&mut file)
                    .take(budget + 1)
                    .read_to_end(&mut bytes)
                    .map_err(|source| LibraryError::Io {
                        file: name.clone(),
                        source,
                    })?;
                budget = budget
                    .checked_sub(bytes.len() as u64)
                    .ok_or(LibraryError::TooLarge)?;
                Ok((name.clone(), bytes))
            })
            .collect()
    }

    /// Reads the one file `name` below `root` in the open `zip`.
    pub(super) fn read_one(
        zip: &mut Zip,
        root: &str,
        name: &str,
    ) -> Result<Vec<u8>, LibraryError> {
        let mut files = Self::read_zip(zip, root, &[name.to_owned()])?;
        Ok(files.remove(name).unwrap_or_default())
    }

    /// Whether the model has the file `name`; a name that climbs out of the model names
    /// none.
    pub fn contains(&self, name: &str) -> Result<bool, LibraryError> {
        let found = match self {
            Self::Folder(root) => {
                Self::inside(name) && root.join(name).is_file()
            },
            Self::Zip { archive, root } => Self::open(archive)?
                .index_for_name(&format!("{root}{name}"))
                .is_some(),
        };
        if !found {
            tracing::debug!("model file {} is not in {:?}", name, self);
        }
        Ok(found)
    }

    /// Whether the model-relative `name` stays inside the model: plain parts only, no
    /// `..`, root or `.`.
    fn inside(name: &str) -> bool {
        Path::new(name)
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
    }

    /// The files directly in folder `dir` of the model, as model-relative paths, sorted;
    /// none when there is no such folder.
    pub fn list(&self, dir: &str) -> Result<Vec<String>, LibraryError> {
        let prefix = format!("{dir}/");
        let mut files: Vec<String> = match self {
            Self::Folder(root) => match std::fs::read_dir(root.join(dir)) {
                Ok(entries) => entries
                    .filter_map(Result::ok)
                    .filter(|entry| {
                        entry.file_type().is_ok_and(|kind| kind.is_file())
                    })
                    .map(|entry| {
                        format!(
                            "{prefix}{}",
                            entry.file_name().to_string_lossy()
                        )
                    })
                    .collect(),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    Vec::new()
                },
                Err(source) => {
                    return Err(LibraryError::Io {
                        file: prefix,
                        source,
                    });
                },
            },
            Self::Zip { archive, root } => {
                let zip = Self::open(archive)?;
                let inside = format!("{root}{prefix}");
                zip.file_names()
                    .filter_map(|name| {
                        let name = name.ok()?;
                        let file = name.strip_prefix(&inside)?;
                        (!file.is_empty() && !file.contains('/'))
                            .then(|| format!("{prefix}{file}"))
                    })
                    .collect()
            },
        };
        files.sort_unstable();
        Ok(files)
    }

    /// Reads the model's `ysm.json`.
    pub fn manifest(&self) -> Result<Vec<u8>, LibraryError> {
        let mut files = self.read(&[MANIFEST.to_owned()])?;
        Ok(files.remove(MANIFEST).unwrap_or_default())
    }

    /// Opens the zip at `archive`.
    pub(super) fn open(archive: &Path) -> Result<Zip, LibraryError> {
        let file = archive.display().to_string();
        let reader =
            File::open(archive).map_err(|source| LibraryError::Io {
                file: file.clone(),
                source,
            })?;
        ZipArchive::new(BufReader::new(reader))
            .map_err(|source| LibraryError::Zip { file, source })
    }
}
