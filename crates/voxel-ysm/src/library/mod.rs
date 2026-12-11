//! The model folder: finds the models and packs in it, folders and zips alike, as YSM 2.6.5
//! does, and reads a model's files out of either.

mod folder;
mod reader;
mod source;

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use typed_builder::TypedBuilder;

use crate::pack::{DisplayFields, Languages, Manifest, Metadata, PackError};
use reader::ModelReader;
pub use source::Source;
use source::Zip;

/// How many folders deep a model may sit below the model folder.
pub const MAX_DEPTH: usize = 16;

/// The most a model's zip may unpack to, in bytes.
pub const MAX_UNPACKED: u64 = 256 << 20;

/// The index that makes a folder a model.
const MANIFEST: &str = "ysm.json";

/// A pack's description; it or the cover makes a folder a pack.
const PACK_INFO: &str = "ysm-pack.json";

/// A pack's cover image.
const PACK_COVER: &str = "ysm-pack.png";

/// A model's files that cannot be read.
#[derive(Debug, thiserror::Error)]
pub enum LibraryError {
    /// A file that cannot be read from disk, or names a path outside the model.
    #[error("{file}: {source}")]
    Io {
        /// The file.
        file: String,
        /// Why.
        source: std::io::Error,
    },
    /// A zip, or a file in it, that cannot be read.
    #[error("{file}: {source}")]
    Zip {
        /// The file.
        file: String,
        /// Why.
        source: zip::result::ZipError,
    },
    /// A zip that unpacks to more than [`MAX_UNPACKED`] bytes.
    #[error("the model unpacks to more than {} MB", MAX_UNPACKED >> 20)]
    TooLarge,
}

/// A group of models, named by its `ysm-pack.json` in the player's language.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackInfo {
    /// Display name.
    pub name: String,
    /// A line describing the pack.
    pub description: String,
    /// Authored pack text and its overrides for subsequent locale changes.
    text: PackFile,
}

/// What the scan read from a model's `ysm.json`.
#[derive(Clone, Debug)]
pub struct EntryMeta {
    /// Credits.
    pub metadata: Metadata,
    /// The textures' names (file stems), in index order.
    pub textures: Vec<String>,
    /// Authored credits and the available overrides, only for translated entries.
    catalog: Option<(Metadata, Languages)>,
}

/// One model the scan found.
#[derive(Debug, TypedBuilder)]
pub struct Entry {
    /// Its path below the model folder, `/`-separated, which names it in the settings.
    pub id: String,
    /// The pack it belongs to, as an index into [`Library::packs`].
    #[builder(default)]
    pub pack: Option<usize>,
    /// Where its files are.
    pub source: Source,
    /// Its credits and textures, or why its index cannot be read.
    pub meta: Result<EntryMeta, String>,
}

/// The models in the model folder.
#[derive(Debug, Default)]
pub struct Library {
    /// The packs entries belong to.
    pub packs: Vec<PackInfo>,
    /// The models, in path order.
    pub entries: Vec<Entry>,
}

impl Library {
    /// Indexes one archive using its original filename, even in a content-addressed cache.
    pub fn archive(path: &Path, filename: &str, locale: &str) -> Self {
        let mut scan = Scan {
            root: path.parent().unwrap_or(path),
            locale,
            library: Self::default(),
        };
        scan.zip(path, None);
        for entry in &mut scan.library.entries {
            let suffix =
                entry.id.split_once('/').map_or("", |(_, inner)| inner);
            entry.id = if suffix.is_empty() {
                filename.to_owned()
            } else {
                format!("{filename}/{suffix}")
            };
        }
        scan.library
    }

    /// Finds every model and pack in `dir`, naming packs in language `locale` (such as
    /// `zh_cn`). Entries that cannot be read are skipped.
    #[must_use]
    pub fn scan(dir: &Path, locale: &str) -> Self {
        let mut scan = Scan {
            root: dir,
            locale,
            library: Self::default(),
        };
        scan.folder(dir, 0, None);
        scan.library
    }

    /// Relocalizes the existing catalog from its scanned translations, including pack headings.
    pub fn select_locale(&mut self, locale: &str) {
        for pack in &mut self.packs {
            pack.select_locale(locale);
        }
        for meta in self
            .entries
            .iter_mut()
            .filter_map(|entry| entry.meta.as_mut().ok())
        {
            if let Some((base, languages)) = &meta.catalog {
                meta.metadata = base.localized(languages.select(locale));
            }
        }
    }
}

impl EntryMeta {
    /// Reads the credits and texture names from the model at `source`.
    pub fn read(source: &Source) -> Result<Self, String> {
        let manifest = Manifest::parse(
            &source.manifest().map_err(|error| error.to_string())?,
        )
        .map_err(|error| error.to_string())?;
        Ok(Self {
            metadata: manifest.metadata(),
            textures: manifest.texture_names(),
            catalog: None,
        })
    }

    /// Reads the model's list entry in the requested language without loading geometry or textures.
    pub fn read_for(source: &Source, locale: &str) -> Result<Self, String> {
        source
            .with_reader(|reader| Self::scan(reader, locale))
            .map_err(|error| error.to_string())
    }

    /// Caches just the list's credits from each dictionary in the open model.
    fn scan(
        reader: &mut ModelReader<'_>,
        locale: &str,
    ) -> Result<Self, PackError> {
        let mut budget = MAX_UNPACKED;
        let manifest =
            Manifest::parse(&reader.read_asset(MANIFEST, &mut budget)?)?;
        let mut languages = Languages::default();
        reader.dictionaries(&manifest, &mut budget, |code, path, bytes| {
            languages.insert(code, path, &bytes, DisplayFields::Credits);
        });
        let base = manifest.metadata();
        let (metadata, catalog) = if languages.is_empty() {
            (base, None)
        } else {
            (
                base.localized(languages.select(locale)),
                Some((base, languages)),
            )
        };
        Ok(Self {
            metadata,
            catalog,
            textures: manifest.texture_names(),
        })
    }
}

/// `ysm-pack.json` as authored.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(default)]
struct PackFile {
    /// Display name.
    name: String,
    /// A line describing the pack.
    description: String,
    /// Per-language overrides, keyed like `zh_cn`.
    lang: HashMap<String, PackText>,
}

/// One language's override of a pack's text.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(default)]
struct PackText {
    /// Display name.
    name: Option<String>,
    /// A line describing the pack.
    description: Option<String>,
}

impl PackInfo {
    /// Reads a pack's description from `bytes`, if it has one, in language `locale`;
    /// unnamed packs take the name `fallback`.
    fn parse(bytes: Option<&[u8]>, fallback: &str, locale: &str) -> Self {
        let mut text: PackFile = bytes
            .and_then(|bytes| serde_json::from_slice(bytes).ok())
            .unwrap_or_default();
        if text.name.is_empty() {
            fallback.clone_into(&mut text.name);
        }
        let mut pack = Self {
            name: String::new(),
            description: String::new(),
            text,
        };
        pack.select_locale(locale);
        pack
    }

    /// Applies the pack's overrides to its authored name and description independently.
    fn select_locale(&mut self, locale: &str) {
        let local = self
            .text
            .lang
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(locale))
            .map(|(_, text)| text);
        for (value, base, localized) in [
            (
                &mut self.name,
                &self.text.name,
                local.and_then(|text| text.name.as_ref()),
            ),
            (
                &mut self.description,
                &self.text.description,
                local.and_then(|text| text.description.as_ref()),
            ),
        ] {
            value.clone_from(
                localized.filter(|s| !s.is_empty()).unwrap_or(base),
            );
        }
    }
}

/// One scan of the model folder.
struct Scan<'a> {
    /// The model folder, which ids are relative to.
    root: &'a Path,
    /// The language packs are named in.
    locale: &'a str,
    /// What has been found so far.
    library: Library,
}

impl Scan<'_> {
    /// Looks through `dir`, `depth` levels below the model folder, for models, packs and
    /// zips; what it finds joins `pack`.
    fn folder(&mut self, dir: &Path, depth: usize, pack: Option<usize>) {
        let children = match fs::read_dir(dir) {
            Ok(children) => children,
            Err(error) => {
                tracing::warn!(
                    "skipping unreadable model folder {}: {error}",
                    dir.display()
                );
                return;
            },
        };
        // Links are not followed: one pointing back up the tree would repeat every model
        // below it at each level, multiplying the list.
        let mut children: Vec<(PathBuf, bool)> = children
            .filter_map(Result::ok)
            .filter_map(|child| {
                let kind = child.file_type().ok()?;
                (!kind.is_symlink()).then(|| (child.path(), kind.is_dir()))
            })
            .collect();
        children.sort();
        let depth = depth + 1;
        for (child, is_dir) in children {
            if is_dir {
                if child.join(MANIFEST).is_file() {
                    let source = Source::Folder(child.clone());
                    let meta = EntryMeta::read_for(&source, self.locale);
                    self.push(&child, "", source, meta, pack);
                } else if pack.is_none()
                    && (child.join(PACK_INFO).is_file()
                        || child.join(PACK_COVER).is_file())
                {
                    let bytes = fs::read(child.join(PACK_INFO)).ok();
                    let info = PackInfo::parse(
                        bytes.as_deref(),
                        &Self::stem(&child),
                        self.locale,
                    );
                    let pack = self.pack(info);
                    self.folder(&child, depth, Some(pack));
                } else if depth < MAX_DEPTH {
                    self.folder(&child, depth, pack);
                }
            } else if child
                .extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("zip"))
            {
                self.zip(&child, pack);
            }
        }
    }

    /// Adds the zip at `path` if it is a model, or its models if it is a pack.
    fn zip(&mut self, path: &Path, pack: Option<usize>) {
        // Every file is read from this one open archive rather than reopening it per model.
        let mut zip = match Source::open(path) {
            Ok(zip) => zip,
            Err(error) => {
                tracing::warn!(
                    "skipping unreadable model zip {}: {error}",
                    path.display()
                );
                return;
            },
        };
        let mut names: Vec<String> = zip
            .file_names()
            .filter_map(|name| name.ok().map(std::borrow::Cow::into_owned))
            .collect();
        names.sort_unstable();
        let locale = self.locale;
        let meta = |zip: &mut Zip, root: &str| {
            EntryMeta::scan(
                &mut ModelReader::Zip {
                    zip,
                    root,
                    names: Some(&names),
                },
                locale,
            )
            .map_err(|error| error.to_string())
        };
        let has = |name: &str| {
            names
                .binary_search_by(|entry| entry.as_str().cmp(name))
                .is_ok()
        };
        // Zip tools often wrap everything in one folder named after the zip.
        let top = names.first().and_then(|first| {
            let top = first
                .split_inclusive('/')
                .next()
                .filter(|top| top.ends_with('/'))?;
            names
                .iter()
                .all(|name| name.starts_with(top))
                .then_some(top)
        });
        let source = |root: &str| Source::Zip {
            archive: path.to_owned(),
            root: root.to_owned(),
        };
        let base = match top {
            Some(top) if !has(MANIFEST) => top,
            _ => "",
        };
        if has(&format!("{base}{MANIFEST}")) {
            let meta = meta(&mut zip, base);
            self.push(path, "", source(base), meta, pack);
            return;
        }
        if !has(&format!("{base}{PACK_INFO}"))
            && !has(&format!("{base}{PACK_COVER}"))
        {
            return;
        }
        let pack = pack.unwrap_or_else(|| {
            let mut budget = MAX_UNPACKED;
            let bytes = ModelReader::Zip {
                zip: &mut zip,
                root: base,
                names: Some(&names),
            }
            .read_asset(PACK_INFO, &mut budget)
            .ok();
            let info = PackInfo::parse(
                bytes.as_deref(),
                &Self::stem(path),
                self.locale,
            );
            self.pack(info)
        });
        let mut roots: Vec<&str> = names
            .iter()
            .filter_map(|name| name.strip_suffix(MANIFEST))
            .filter(|root| {
                root.strip_prefix(base).is_some_and(|inner| {
                    inner.ends_with('/')
                        && inner.matches('/').count() <= MAX_DEPTH
                })
            })
            .collect();
        roots.sort_unstable();
        let mut models: Vec<&str> = Vec::new();
        for root in roots {
            // A model's own folders are not searched; sorted, they follow the model.
            if !models.last().is_some_and(|model| root.starts_with(model)) {
                models.push(root);
            }
        }
        for root in models {
            let inner = root
                .strip_prefix(base)
                .unwrap_or(root)
                .trim_end_matches('/');
            let meta = meta(&mut zip, root);
            self.push(path, inner, source(root), meta, Some(pack));
        }
    }

    /// Records the model at `path` (and `inner`, its folder inside a zip pack), with what
    /// its index says.
    fn push(
        &mut self,
        path: &Path,
        inner: &str,
        source: Source,
        meta: Result<EntryMeta, String>,
        pack: Option<usize>,
    ) {
        let relative = path.strip_prefix(self.root).unwrap_or(path);
        let mut id = relative
            .components()
            .map(|part| part.as_os_str().to_string_lossy())
            .collect::<Vec<_>>()
            .join("/");
        if !inner.is_empty() {
            id = format!("{id}/{inner}");
        }
        self.library.entries.push(
            Entry::builder()
                .id(id)
                .pack(pack)
                .source(source)
                .meta(meta)
                .build(),
        );
    }

    /// Adds a pack and returns its index.
    fn pack(&mut self, info: PackInfo) -> usize {
        self.library.packs.push(info);
        self.library.packs.len() - 1
    }

    /// The name of the folder or file at `path`, without its extension.
    fn stem(path: &Path) -> String {
        path.file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_default()
    }
}
