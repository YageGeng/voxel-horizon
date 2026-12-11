//! A folder or an open ZIP rooted at one model, including its optional dictionaries and sound clips.

use std::io::{self, Read as _};
use std::path::Path;

use super::folder::AssetFolder;

use crate::pack::Manifest;

use super::source::Zip;
use super::{LibraryError, Source};

/// An open model root; pack scans can reuse a sorted archive index across models.
pub(super) enum ModelReader<'a> {
    Folder(&'a Path),
    Zip {
        zip: &'a mut Zip,
        root: &'a str,
        names: Option<&'a [String]>,
    },
}

/// A discovered directory entry. Reading its metadata never opens the encoded audio stream.
pub(super) enum OptionalFile<'a> {
    Folder(&'a AssetFolder, &'a str),
    Archive(&'a mut Zip, usize),
}

impl OptionalFile<'_> {
    /// Validates the regular-file type and obtains its uncompressed length without reading its contents.
    fn size(&self) -> io::Result<u64> {
        match self {
            Self::Folder(folder, name) => folder.size(name),
            Self::Archive(zip, index) => {
                let file = zip.by_index_data(*index)?;
                if !file.is_file()
                    || file.unix_mode().is_some_and(|mode| {
                        !matches!(mode & 0o170_000, 0 | 0o100_000)
                    })
                {
                    return Err(io::ErrorKind::InvalidInput.into());
                }
                Ok(file.size())
            },
        }
    }

    /// Reads this exact entry while enforcing the remaining budget against actual bytes.
    pub(super) fn read(
        self,
        path: &str,
        budget: &mut u64,
    ) -> Result<Vec<u8>, LibraryError> {
        match self {
            Self::Folder(folder, name) => folder
                .read(name, *budget)
                .inspect(|bytes| *budget -= bytes.len() as u64)
                .map_err(|source| LibraryError::Io {
                    file: path.into(),
                    source,
                }),
            Self::Archive(zip, index) => {
                let file = zip.by_index(index).map_err(|source| {
                    LibraryError::Zip {
                        file: path.into(),
                        source,
                    }
                })?;
                ModelReader::read_entry(file, path, budget)
            },
        }
    }
}

impl ModelReader<'_> {
    /// Visits each readable dictionary in a deterministic order within the caller's budget.
    pub(super) fn dictionaries(
        &mut self,
        manifest: &Manifest,
        budget: &mut u64,
        mut visit: impl FnMut(&str, &str, Vec<u8>),
    ) {
        if let Some(dir) = manifest.language_dir() {
            self.optional_files(dir, ".json", |code, path, _, entry| {
                visit(code, path, entry.read(path, budget)?);
                Ok(())
            });
        }
    }

    /// Visits direct regular files in deterministic order, leaving payload access to the caller.
    pub(super) fn optional_files(
        &mut self,
        dir: &str,
        suffix: &str,
        mut visit: impl FnMut(
            &str,
            &str,
            u64,
            OptionalFile<'_>,
        ) -> Result<(), LibraryError>,
    ) {
        let Ok(()) =
            self.visit_files(dir, suffix, |name, path, size, entry| {
                if let Err(error) = visit(name, path, size, entry) {
                    tracing::warn!(
                        "skipping optional model file {path}: {error}"
                    );
                }
                Ok::<_, std::convert::Infallible>(())
            });
    }

    /// Keeps the directory open for the whole visit. Unavailable asset directories are skipped;
    /// once a regular file is found, its consumer decides whether a failed read stops the load.
    pub(super) fn visit_files<E>(
        &mut self,
        dir: &str,
        suffix: &str,
        mut visit: impl FnMut(&str, &str, u64, OptionalFile<'_>) -> Result<(), E>,
    ) -> Result<(), E> {
        let folder = match self {
            Self::Folder(root) => match AssetFolder::open(root, dir) {
                Ok(folder) => Some(folder),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    return Ok(());
                },
                Err(error) => {
                    tracing::warn!(
                        "skipping model asset directory {}: {error}",
                        root.join(dir).display()
                    );
                    return Ok(());
                },
            },
            Self::Zip { .. } => None,
        };
        let paths =
            match &folder {
                Some(folder) => folder.files(dir, suffix).map_err(|source| {
                    LibraryError::Io {
                        file: dir.to_owned(),
                        source,
                    }
                }),
                None => self.list(dir),
            };
        let paths = match paths {
            Ok(paths) => paths,
            Err(error) => {
                tracing::warn!("skipping model asset directory {dir}: {error}");
                return Ok(());
            },
        };
        for path in paths {
            let Some((_, file)) = path.rsplit_once('/') else {
                continue;
            };
            let Some(code) =
                file.strip_suffix(suffix).filter(|code| !code.is_empty())
            else {
                continue;
            };
            let entry = match (&folder, &mut *self) {
                (Some(folder), _) => OptionalFile::Folder(folder, file),
                (_, Self::Zip { zip, root, .. }) => {
                    let Some(index) =
                        zip.index_for_name(&format!("{root}{path}"))
                    else {
                        continue;
                    };
                    OptionalFile::Archive(zip, index)
                },
                _ => unreachable!("folder opened before enumeration"),
            };
            match entry.size() {
                Ok(size) => visit(code, &path, size, entry)?,
                Err(error) => {
                    tracing::warn!("skipping model file {path}: {error}")
                },
            }
        }
        Ok(())
    }

    /// Lists direct children; folder and archive paths are relative to the same model.
    pub(super) fn list(&self, dir: &str) -> Result<Vec<String>, LibraryError> {
        if !Source::inside(dir) {
            return Ok(Vec::new());
        }
        let prefix = format!("{dir}/");
        let mut files = Vec::new();
        match self {
            Self::Folder(root) => {
                let folder = root.join(dir);
                let entries = match std::fs::read_dir(&folder) {
                    Ok(entries) => entries,
                    Err(error)
                        if error.kind() == std::io::ErrorKind::NotFound =>
                    {
                        return Ok(files);
                    },
                    Err(source) => {
                        return Err(LibraryError::Io {
                            file: folder.display().to_string(),
                            source,
                        });
                    },
                };
                files.extend(
                    entries
                        .filter_map(Result::ok)
                        .filter(|entry| {
                            entry.file_type().is_ok_and(|kind| kind.is_file())
                        })
                        .filter_map(|entry| {
                            Some(format!(
                                "{prefix}{}",
                                entry.file_name().to_str()?
                            ))
                        }),
                );
            },
            Self::Zip { zip, root, names } => {
                let inside = format!("{root}{prefix}");
                let mut child = |name: &str| {
                    if let Some(file) = name
                        .strip_prefix(&inside)
                        .filter(|file| !file.is_empty() && !file.contains('/'))
                    {
                        files.push(format!("{prefix}{file}"));
                    }
                };
                if let Some(names) = names {
                    let start = names.partition_point(|name| name < &inside);
                    for name in names
                        .iter()
                        .skip(start)
                        .take_while(|name| name.starts_with(&inside))
                    {
                        child(name);
                    }
                    return Ok(files);
                }
                for name in zip.file_names().flatten() {
                    child(&name);
                }
            },
        }
        files.sort_unstable();
        Ok(files)
    }

    /// Reads a required asset against the model's remaining archive budget.
    pub(super) fn read_asset(
        &mut self,
        name: &str,
        budget: &mut u64,
    ) -> Result<Vec<u8>, LibraryError> {
        match self {
            Self::Folder(root) => {
                let bytes = if !Source::inside(name) {
                    Err(std::io::ErrorKind::InvalidInput.into())
                } else if let Some((dir, file)) = name.rsplit_once('/')
                    && file.ends_with(".molang")
                {
                    // The model's script directory can change between discovery and loading.
                    AssetFolder::open(root, dir)
                        .and_then(|folder| folder.read(file, *budget))
                        .inspect(|bytes| *budget -= bytes.len() as u64)
                } else {
                    std::fs::read(root.join(name))
                };
                bytes.map_err(|source| LibraryError::Io {
                    file: name.to_owned(),
                    source,
                })
            },
            Self::Zip { zip, root, .. } => {
                let file = zip.by_name(&format!("{root}{name}")).map_err(
                    |source| LibraryError::Zip {
                        file: name.into(),
                        source,
                    },
                )?;
                Self::read_entry(file, name, budget)
            },
        }
    }

    /// Reads one entry from an open archive and charges its unpacked bytes against the model.
    fn read_entry(
        mut file: zip::read::ZipFile<'_, std::io::BufReader<std::fs::File>>,
        name: &str,
        budget: &mut u64,
    ) -> Result<Vec<u8>, LibraryError> {
        // Check the declared size before allocating and cap the stream independently.
        if file.size() > *budget {
            return Err(LibraryError::TooLarge);
        }
        let mut bytes = Vec::new();
        let result = (&mut file).take(*budget + 1).read_to_end(&mut bytes);
        let fits = bytes.len() as u64 <= *budget;
        *budget = budget.saturating_sub(bytes.len() as u64);
        if !fits {
            return Err(LibraryError::TooLarge);
        }
        result.map_err(|source| LibraryError::Io {
            file: name.to_owned(),
            source,
        })?;
        Ok(bytes)
    }
}
