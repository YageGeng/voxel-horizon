//! A folder or an open ZIP rooted at one model, including its optional dictionaries.

use std::io::Read as _;
use std::path::Path;

use super::dictionary::DictionaryFolder;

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

/// Optional dictionaries must be regular entries at the time of the read.
#[derive(Clone, Copy)]
enum AssetKind {
    Required,
    Dictionary,
}

impl ModelReader<'_> {
    /// Visits each readable dictionary in a deterministic order within the caller's budget.
    pub(super) fn dictionaries(
        &mut self,
        manifest: &Manifest,
        budget: &mut u64,
        mut visit: impl FnMut(&str, &str, Vec<u8>),
    ) {
        let Some(dir) = manifest.language_dir() else {
            return;
        };
        let folder = match self {
            Self::Folder(root) => match DictionaryFolder::open(root, dir) {
                Ok(folder) => Some(folder),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    return;
                },
                Err(error) => {
                    tracing::warn!(
                        "skipping model language directory {}: {error}",
                        root.join(dir).display()
                    );
                    return;
                },
            },
            Self::Zip { .. } => None,
        };
        let paths = match &folder {
            Some(folder) => {
                folder.files(dir).map_err(|source| LibraryError::Io {
                    file: dir.to_owned(),
                    source,
                })
            },
            None => self.list(dir),
        };
        let paths = match paths {
            Ok(paths) => paths,
            Err(error) => {
                tracing::warn!(
                    "skipping model language directory {dir}: {error}"
                );
                return;
            },
        };
        for path in paths {
            let Some((_, file)) = path.rsplit_once('/') else {
                continue;
            };
            let Some(code) =
                file.strip_suffix(".json").filter(|code| !code.is_empty())
            else {
                continue;
            };
            let bytes = match &folder {
                Some(folder) => {
                    folder.read(file).map_err(|source| LibraryError::Io {
                        file: path.clone(),
                        source,
                    })
                },
                None => self.read(&path, budget, AssetKind::Dictionary),
            };
            match bytes {
                Ok(bytes) => visit(code, &path, bytes),
                Err(error) => tracing::warn!(
                    "skipping model language file {path}: {error}"
                ),
            }
        }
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
        self.read(name, budget, AssetKind::Required)
    }

    /// Reads one asset from the open model and charges archive bytes to the caller.
    fn read(
        &mut self,
        name: &str,
        budget: &mut u64,
        kind: AssetKind,
    ) -> Result<Vec<u8>, LibraryError> {
        match self {
            Self::Folder(root) => {
                let bytes = if Source::inside(name) {
                    std::fs::read(root.join(name))
                } else {
                    Err(std::io::ErrorKind::InvalidInput.into())
                };
                bytes.map_err(|source| LibraryError::Io {
                    file: name.to_owned(),
                    source,
                })
            },
            Self::Zip { zip, root, .. } => {
                Self::read_entry(zip, root, name, budget, kind)
            },
        }
    }

    /// Reads one entry from an open archive and charges its unpacked bytes against the model.
    fn read_entry(
        zip: &mut Zip,
        root: &str,
        name: &str,
        budget: &mut u64,
        kind: AssetKind,
    ) -> Result<Vec<u8>, LibraryError> {
        let mut file =
            zip.by_name(&format!("{root}{name}")).map_err(|source| {
                LibraryError::Zip {
                    file: name.to_owned(),
                    source,
                }
            })?;
        // ZIP links and special entries are never dictionaries, even with a JSON suffix.
        if matches!(kind, AssetKind::Dictionary)
            && (!file.is_file()
                || file.unix_mode().is_some_and(|mode| {
                    !matches!(mode & 0o170_000, 0 | 0o100_000)
                }))
        {
            return Err(LibraryError::Io {
                file: name.to_owned(),
                source: std::io::ErrorKind::InvalidInput.into(),
            });
        }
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
