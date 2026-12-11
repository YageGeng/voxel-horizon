//! Reading a model's files out of its folder or zip.

use std::collections::HashMap;
use std::fs::File;
use std::io::BufReader;
use std::path::{Component, Path, PathBuf};

use zip::ZipArchive;

use crate::pack::Manifest;

use super::reader::ModelReader;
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
        self.read_assets(names, None)
    }

    /// Reads required assets first; optional translations use the remaining archive budget.
    pub(crate) fn read_assets(
        &self,
        required: &[String],
        manifest: Option<&Manifest>,
    ) -> Result<HashMap<String, Vec<u8>>, LibraryError> {
        self.with_reader(|reader| {
            let mut budget = MAX_UNPACKED;
            let mut files = HashMap::new();
            for name in required {
                files.insert(
                    name.clone(),
                    reader.read_asset(name, &mut budget)?,
                );
            }
            if let Some(manifest) = manifest {
                reader.dictionaries(manifest, &mut budget, |_, path, bytes| {
                    files.insert(path.to_owned(), bytes);
                });
            }
            Ok(files)
        })
    }

    /// Keeps the same model root and archive open for a complete operation.
    pub(super) fn with_reader<T, E: From<LibraryError>>(
        &self,
        f: impl FnOnce(&mut ModelReader<'_>) -> Result<T, E>,
    ) -> Result<T, E> {
        match self {
            Self::Folder(root) => f(&mut ModelReader::Folder(root)),
            Self::Zip { archive, root } => f(&mut ModelReader::Zip {
                zip: &mut Self::open(archive)?,
                root,
                names: None,
            }),
        }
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
    pub(crate) fn inside(name: &str) -> bool {
        Path::new(name)
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
    }

    /// The files directly in folder `dir` of the model, as model-relative paths, sorted;
    /// none when there is no such folder.
    pub fn list(&self, dir: &str) -> Result<Vec<String>, LibraryError> {
        self.with_reader(|reader| reader.list(dir))
    }

    /// Reads the model's `ysm.json`.
    pub fn manifest(&self) -> Result<Vec<u8>, LibraryError> {
        let mut budget = MAX_UNPACKED;
        self.with_reader(|reader| reader.read_asset(MANIFEST, &mut budget))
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
