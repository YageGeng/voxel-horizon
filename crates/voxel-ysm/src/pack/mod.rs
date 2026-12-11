//! YSM model packs (`ysm.json` spec 2): the index lists the files, and building compiles
//! them into one [`Pack`]. Reading bytes is the caller's job, so the engine's asset loader
//! and plain folders share this code.

mod file;
mod language;

pub(crate) use language::DisplayFields;
pub use language::{Languages, ModelText};

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write as _;
use std::path::Path;

use serde_json::Value as Json;
use typed_builder::TypedBuilder;

use crate::animation::{
    AnimationError, AnimationSet, BadExpression, CompileCtx,
};
use crate::controller::{Controllers, TableReader};
use crate::geometry::{Geometry, GeometryError};
use crate::library::{LibraryError, Source};
use crate::molang::VariableLayout;
use crate::roulette::{Roulette, RouletteReader};
use file::ManifestFile;

/// How many bad expressions a summary names.
const SUMMARY_PLACES: usize = 5;

/// The animation role that drives the first-person arm model.
const FP_ARM: &str = "fp_arm";

/// The animation role of the roulette's animations, which belong to their own model.
const EXTRA: &str = "extra";

/// A pack that cannot be read.
#[derive(Debug, thiserror::Error)]
pub enum PackError {
    /// A JSON file that does not parse.
    #[error("{file}: {source}")]
    Json {
        /// The file.
        file: String,
        /// Why.
        source: serde_json::Error,
    },
    /// A file the index names is absent.
    #[error("{file} is missing")]
    MissingFile {
        /// The file.
        file: String,
    },
    /// An index of another format revision.
    #[error("ysm.json spec {found} is not supported; only spec 2 is")]
    Spec {
        /// The revision found.
        found: u32,
    },
    /// The index names no main model.
    #[error("ysm.json names no main player model")]
    NoMainModel,
    /// A geometry file that cannot be read.
    #[error("{file}: {source}")]
    Geometry {
        /// The file.
        file: String,
        /// Why.
        source: GeometryError,
    },
    /// An animation file that cannot be read.
    #[error("{file}: {source}")]
    Animation {
        /// The file.
        file: String,
        /// Why.
        source: AnimationError,
    },
    /// A file that cannot be read from the model's folder or zip.
    #[error(transparent)]
    Read(#[from] LibraryError),
}

/// Binary resources needed by the model consumer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModelRead {
    /// Discover the names and sizes of regular clips using only directory metadata.
    Inspect,
    /// Read textures and indexed clips for display and playback.
    Wear,
}

/// Model files and their sound index from one visit to the source.
#[derive(Default)]
pub(crate) struct ModelFiles {
    pub(crate) bytes: HashMap<String, Vec<u8>>,
    pub(crate) sounds: BTreeMap<String, String>,
}

/// A built pack and its file data for consumers that prepare engine assets.
pub struct LoadedModel {
    pub pack: Pack,
    pub diagnostics: Diagnostics,
    pub files: HashMap<String, Vec<u8>>,
}

/// A parsed `ysm.json`.
#[derive(Debug)]
pub struct Manifest(ManifestFile);

impl Manifest {
    /// Reads an index; only spec 2 is accepted.
    pub fn parse(bytes: &[u8]) -> Result<Self, PackError> {
        let file: ManifestFile =
            serde_json::from_slice(bytes).map_err(|source| {
                PackError::Json {
                    file: "ysm.json".to_owned(),
                    source,
                }
            })?;
        if file.spec != 2 {
            return Err(PackError::Spec { found: file.spec });
        }
        Ok(Self(file))
    }

    /// Reads the index at `source` and every JSON file it names, keyed by path.
    fn read_json(
        source: &Source,
    ) -> Result<(Self, HashMap<String, Vec<u8>>), PackError> {
        let manifest = Self::parse(&source.manifest()?)?;
        let files = manifest.read_source(source, false)?;
        Ok((manifest, files))
    }

    /// The directory of language files, restricted to paths within this model.
    pub(crate) fn language_dir(&self) -> Option<&str> {
        Self::asset_dir(&self.0.files.language_path, "lang")
    }

    /// The direct children of this directory supply the model's local sound names.
    pub fn sound_dir(&self) -> Option<&str> {
        Self::asset_dir(&self.0.files.sound_path, "sounds")
    }

    /// The directory containing this model's controller and lifecycle scripts.
    pub(crate) fn function_dir(&self) -> Option<&str> {
        Self::asset_dir(&self.0.files.function_path, "functions")
    }

    /// Resolves an optional asset directory relative to this model's root.
    fn asset_dir<'a>(value: &'a Json, default: &'a str) -> Option<&'a str> {
        let dir = match value {
            Json::Null => default,
            Json::String(path) => path.trim_end_matches('/'),
            _ => {
                tracing::warn!(
                    "ignoring non-string model directory for {default}"
                );
                return None;
            },
        };
        if dir.is_empty() || !Source::inside(dir) {
            tracing::warn!(
                "ignoring invalid model directory {dir:?} for {default}"
            );
            return None;
        }
        Some(dir)
    }

    /// Reads a model's required files and any readable translations. JSON-only callers can
    /// omit binary textures and sounds; an unreadable optional dictionary never blocks the rig.
    pub fn read_source(
        &self,
        source: &Source,
        with_binary_assets: bool,
    ) -> Result<HashMap<String, Vec<u8>>, LibraryError> {
        Ok(self
            .read_files(source, with_binary_assets.then_some(ModelRead::Wear))?
            .bytes)
    }

    /// Builds from an explicit use of the model, passing the discovered clip index through intact.
    pub fn load(
        self,
        source: &Source,
        mode: ModelRead,
        fallback: Option<&Fallback>,
    ) -> Result<LoadedModel, PackError> {
        let ModelFiles { bytes, sounds } =
            self.read_files(source, Some(mode))?;
        let (pack, diagnostics) =
            Pack::build_indexed(self, &bytes, sounds, fallback)?;
        Ok(LoadedModel {
            pack,
            diagnostics,
            files: bytes,
        })
    }

    /// Reads definitions for every consumer; only wearing needs binary payloads.
    fn read_files(
        &self,
        source: &Source,
        mode: Option<ModelRead>,
    ) -> Result<ModelFiles, LibraryError> {
        let mut required = self.declared_files_in(source)?;
        if mode != Some(ModelRead::Wear) {
            required.retain(|file| {
                file.ends_with(".json") || file.ends_with(".molang")
            });
        }
        source.read_assets(&required, Some(self), mode)
    }

    /// Lists declared assets and scripts for a strict batch read. Missing controllers
    /// are reported by the builder; language dictionaries are optional in `read_source`.
    pub fn files_in(
        &self,
        source: &Source,
    ) -> Result<Vec<String>, LibraryError> {
        let mut files = self.declared_files_in(source)?;
        if let Some(dir) = self.function_dir() {
            source.list_scripts(dir, &mut files)?;
        }
        Ok(files)
    }

    /// Collects the manifest's declared assets before discovering any script directory entries.
    fn declared_files_in(
        &self,
        source: &Source,
    ) -> Result<Vec<String>, LibraryError> {
        let mut missing = Vec::new();
        for path in self.0.files.player.controllers() {
            if !source.contains(path)? {
                missing.push(path);
            }
        }
        let mut files = self.files();
        files.retain(|file| !missing.contains(&file.as_str()));
        Ok(files)
    }

    /// The player files the index names, relative to the pack root: models, then
    /// animations, then controllers, then textures.
    #[must_use]
    pub fn files(&self) -> Vec<String> {
        let player = &self.0.files.player;
        let paths = player.model.values().chain(player.animation.values());
        paths
            .filter_map(Json::as_str)
            .chain(player.controllers())
            .chain(player.textures())
            .map(str::to_owned)
            .collect()
    }

    /// The model's credits.
    #[must_use]
    pub fn metadata(&self) -> Metadata {
        let file = &self.0.metadata;
        // Authors and licences are objects in the spec, but plain strings turn up too.
        let text = |value: &Json, key: &str| {
            value
                .as_str()
                .or_else(|| value.get(key).and_then(Json::as_str))
                .map(str::to_owned)
        };
        let (author_indices, authors) = file
            .authors
            .iter()
            .enumerate()
            .filter_map(|(i, author)| Some((i, text(author, "name")?)))
            .unzip();
        Metadata::builder()
            .name(file.name.clone())
            .tips(file.tips.clone())
            .authors(authors)
            .author_indices(author_indices)
            .license(text(&file.license, "type").unwrap_or_default())
            .build()
    }

    /// The textures' file stems, which name them to the player.
    #[must_use]
    pub fn texture_names(&self) -> Vec<String> {
        self.0
            .files
            .player
            .textures()
            .map(|path| {
                Path::new(path)
                    .file_stem()
                    .and_then(|stem| stem.to_str())
                    .unwrap_or(path)
                    .to_owned()
            })
            .collect()
    }
}

/// The default model's animations, which complete packs that lack some: tracks for bones
/// a pack does not have are dropped.
#[derive(Clone, Debug, Default)]
pub struct Fallback {
    /// Body animation files: path and contents.
    pub body: Vec<(String, Vec<u8>)>,
    /// First-person arm animation files.
    pub arm: Vec<(String, Vec<u8>)>,
    /// Whether a timeline key's lines run as one program, as the default model says.
    pub merge_multiline: bool,
}

impl Fallback {
    /// The animation files `manifest` names, but the roulette's, read from `files`.
    #[must_use]
    pub fn of(manifest: &Manifest, files: &HashMap<String, Vec<u8>>) -> Self {
        let index = &manifest.0;
        let mut fallback = Self {
            merge_multiline: index.properties.merge_multiline_expr,
            ..Self::default()
        };
        for (role, path) in &index.files.player.animation {
            let Some((path, bytes)) = path
                .as_str()
                .filter(|_| role != EXTRA)
                .and_then(|path| files.get_key_value(path))
            else {
                continue;
            };
            let target = if role == FP_ARM {
                &mut fallback.arm
            } else {
                &mut fallback.body
            };
            target.push((path.clone(), bytes.clone()));
        }
        fallback
    }

    /// The animations of the model in folder `root`.
    pub fn read_dir(root: &Path) -> Result<Self, PackError> {
        let (manifest, files) =
            Manifest::read_json(&Source::Folder(root.to_owned()))?;
        Ok(Self::of(&manifest, &files))
    }
}

/// Who made a model and under what terms, as its index states.
#[derive(Clone, Debug, Default, TypedBuilder)]
pub struct Metadata {
    /// Display name.
    pub name: String,
    /// A line shown under the name.
    pub tips: String,
    /// Author names.
    pub authors: Vec<String>,
    /// Original positions of readable author names in the manifest.
    #[builder(default)]
    pub author_indices: Vec<usize>,
    /// The licence's name.
    pub license: String,
}

impl Metadata {
    /// Resolves the fields shown by the selector, retaining each author's manifest index.
    #[must_use]
    pub fn localized(&self, text: ModelText<'_>) -> Self {
        let authors = self
            .authors
            .iter()
            .enumerate()
            .map(|(i, name)| {
                let index = self.author_indices.get(i).copied().unwrap_or(i);
                text.text(&format!("metadata.authors.{index}.name"), name)
                    .to_owned()
            })
            .collect();
        Self::builder()
            .name(text.text("metadata.name", &self.name).to_owned())
            .tips(text.text("metadata.tips", &self.tips).to_owned())
            .authors(authors)
            .license(self.license.clone())
            .author_indices(self.author_indices.clone())
            .build()
    }
}

/// Model settings that change how it is drawn and evaluated.
#[derive(Clone, Debug, TypedBuilder)]
pub struct Properties {
    /// Horizontal render scale.
    pub width_scale: f32,
    /// Vertical render scale.
    pub height_scale: f32,
    /// The texture shown by default, by file stem.
    #[builder(default)]
    pub default_texture: Option<String>,
    /// Whether a timeline key's lines run as one program.
    pub merge_multiline: bool,
    /// YSM 2.x semantics (`origin_ver` below 3), such as dividing by zero to 0.
    pub legacy: bool,
}

/// Problems that did not stop the pack from loading.
#[derive(Clone, Debug, Default)]
pub struct Diagnostics {
    /// Expressions that failed to compile and read 0.
    pub bad: Vec<BadExpression>,
    /// Builtin names this runtime does not answer, which read 0.
    pub unknown: BTreeSet<String>,
    /// Roulette slots and config forms left out, and why.
    pub roulette: Vec<String>,
    /// Controllers, states, animations and functions left out, and why.
    pub controllers: Vec<String>,
}

impl Diagnostics {
    /// One line describing the problems, if there are any.
    #[must_use]
    pub fn summary(&self) -> Option<String> {
        if self.bad.is_empty()
            && self.unknown.is_empty()
            && self.roulette.is_empty()
            && self.controllers.is_empty()
        {
            return None;
        }
        let mut summary = String::new();
        if !self.bad.is_empty() {
            let _ = write!(
                summary,
                "{} Molang expressions failed to compile and read 0 (",
                self.bad.len()
            );
            for (i, bad) in self.bad.iter().take(SUMMARY_PLACES).enumerate() {
                let separator = if i == 0 { "" } else { "; " };
                let _ = write!(
                    summary,
                    "{separator}{}: {}",
                    bad.location, bad.error
                );
            }
            summary.push(')');
        }
        if !self.unknown.is_empty() {
            let separator = if summary.is_empty() { "" } else { "; " };
            let names: Vec<&str> =
                self.unknown.iter().map(String::as_str).collect();
            let _ = write!(
                summary,
                "{separator}unknown names read 0: {}",
                names.join(", ")
            );
        }
        if !self.roulette.is_empty() {
            let separator = if summary.is_empty() { "" } else { "; " };
            let _ = write!(
                summary,
                "{separator}roulette: {}",
                self.roulette.join(", ")
            );
        }
        if !self.controllers.is_empty() {
            let separator = if summary.is_empty() { "" } else { "; " };
            let _ = write!(
                summary,
                "{separator}controllers: {}",
                self.controllers.join(", ")
            );
        }
        Some(summary)
    }
}

/// A loaded player model.
#[derive(Debug, TypedBuilder)]
pub struct Pack {
    /// Display translations supplied with this model.
    #[builder(default)]
    pub languages: Languages,
    /// Who made it.
    pub metadata: Metadata,
    /// How it is drawn and evaluated.
    pub properties: Properties,
    /// The body.
    pub main: Geometry,
    /// The first-person arms, if the pack has them.
    #[builder(default)]
    pub arm: Option<Geometry>,
    /// Every animation of the body, from all files but the first-person one.
    pub animations: AnimationSet,
    /// The first-person arms' animations.
    pub arm_animations: AnimationSet,
    /// Texture paths relative to the pack root.
    pub textures: Vec<String>,
    /// Embedded clip names mapped to their model-relative Ogg paths.
    #[builder(default)]
    pub sounds: BTreeMap<String, String>,
    /// The extra-animation roulette.
    pub roulette: Roulette,
    /// The model's own controllers.
    #[builder(default)]
    pub controllers: Controllers,
    /// Slots of every `v.*` variable the programs use.
    pub layout: VariableLayout,
}

impl Pack {
    /// Builds the pack `manifest` describes from `files` (pack-relative path → bytes).
    /// Textures are not read here.
    /// Animations the pack lacks are taken from `fallback`, when given.
    pub fn build(
        manifest: Manifest,
        files: &HashMap<String, Vec<u8>>,
        fallback: Option<&Fallback>,
    ) -> Result<(Self, Diagnostics), PackError> {
        let mut sounds = BTreeMap::new();
        if let Some(dir) = manifest.sound_dir() {
            let prefix = format!("{dir}/");
            for path in files.keys() {
                if let Some(name) = path
                    .strip_prefix(&prefix)
                    .and_then(|p| p.strip_suffix(".ogg"))
                    && !name.is_empty()
                    && !name.contains('/')
                {
                    sounds.insert(name.to_owned(), path.clone());
                }
            }
        }
        Self::build_indexed(manifest, files, sounds, fallback)
    }

    /// Compiles model definitions with an existing index, without scanning or opening clip data.
    fn build_indexed(
        manifest: Manifest,
        files: &HashMap<String, Vec<u8>>,
        sounds: BTreeMap<String, String>,
        fallback: Option<&Fallback>,
    ) -> Result<(Self, Diagnostics), PackError> {
        let metadata = manifest.metadata();
        let languages = Languages::from_files(&manifest, files);
        let function_dir = manifest.function_dir();
        let Manifest(index) = &manifest;
        let read = |file: &str| {
            files.get(file).ok_or_else(|| PackError::MissingFile {
                file: file.to_owned(),
            })
        };
        let geometry = |file: &str| {
            Geometry::parse(read(file)?).map_err(|source| PackError::Geometry {
                file: file.to_owned(),
                source,
            })
        };
        let player = &index.files.player;
        let model = |role: &str| player.model.get(role).and_then(Json::as_str);
        let main = geometry(model("main").ok_or(PackError::NoMainModel)?)?;
        let arm = model("arm").map(geometry).transpose()?;
        let properties = Properties::builder()
            .width_scale(index.properties.width_scale)
            .height_scale(index.properties.height_scale)
            .default_texture(index.properties.default_texture.clone())
            .merge_multiline(index.properties.merge_multiline_expr)
            .legacy(index.properties.legacy())
            .build();
        let mut layout = VariableLayout::default();
        let mut diagnostics = Diagnostics::default();
        let mut animations = AnimationSet::default();
        let mut arm_animations = AnimationSet::default();
        for (role, path) in &player.animation {
            let Some(path) = path.as_str() else {
                continue;
            };
            let (skeleton, target) = if role == FP_ARM {
                let Some(arm) = &arm else {
                    continue;
                };
                (&arm.skeleton, &mut arm_animations)
            } else {
                (&main.skeleton, &mut animations)
            };
            let mut ctx = CompileCtx::builder()
                .layout(&mut layout)
                .unknown(&mut diagnostics.unknown)
                .bad(&mut diagnostics.bad)
                .merge_multiline(properties.merge_multiline)
                .file(path)
                .build();
            let set = AnimationSet::parse(read(path)?, skeleton, &mut ctx)
                .map_err(|source| PackError::Animation {
                    file: path.to_owned(),
                    source,
                })?;
            target.extend(set);
        }
        if let Some(fallback) = fallback {
            // The default model's own warnings are not this model's.
            let mut ignored = Diagnostics::default();
            let roles = [
                (&fallback.body, Some(&main.skeleton), &mut animations),
                (
                    &fallback.arm,
                    arm.as_ref().map(|arm| &arm.skeleton),
                    &mut arm_animations,
                ),
            ];
            for (files, skeleton, target) in roles {
                let Some(skeleton) = skeleton else {
                    continue;
                };
                for (path, bytes) in files {
                    let mut ctx = CompileCtx::builder()
                        .layout(&mut layout)
                        .unknown(&mut ignored.unknown)
                        .bad(&mut ignored.bad)
                        .merge_multiline(fallback.merge_multiline)
                        .file(path)
                        .build();
                    if let Ok(set) =
                        AnimationSet::parse(bytes, skeleton, &mut ctx)
                    {
                        target.fill(set);
                    }
                }
            }
        }
        let controller_files: Vec<(&str, &[u8])> = player
            .controllers()
            .filter_map(|path| {
                let bytes = files.get(path);
                if bytes.is_none() {
                    diagnostics
                        .controllers
                        .push(format!("controller file {path} is missing"));
                }
                Some((path, bytes?.as_slice()))
            })
            .collect();
        let controllers = TableReader::builder()
            .animations(&animations)
            .skeleton(&main.skeleton)
            .layout(&mut layout)
            .unknown(&mut diagnostics.unknown)
            .report(&mut diagnostics.controllers)
            .build()
            .read(
                controller_files,
                files.iter().filter_map(|(path, bytes)| {
                    let (dir, file) = path.rsplit_once('/')?;
                    (Some(dir) == function_dir && file.ends_with(".molang"))
                        .then_some((path.as_str(), bytes.as_slice()))
                }),
            );
        let roulette = RouletteReader {
            layout: &mut layout,
            unknown: &mut diagnostics.unknown,
            report: &mut diagnostics.roulette,
        }
        .read(
            &index.properties.extra_animation,
            &index.properties.extra_animation_classify,
            &index.properties.extra_animation_buttons,
        );
        if !controllers.events.init.is_empty()
            || !controllers.events.update.is_empty()
        {
            tracing::debug!(
                "loaded {} player_init and {} player_update handlers for model {}",
                controllers.events.init.len(),
                controllers.events.update.len(),
                metadata.name
            );
        }
        let textures = player.textures().map(str::to_owned).collect();
        let pack = Self::builder()
            .sounds(sounds)
            .languages(languages)
            .metadata(metadata)
            .properties(properties)
            .main(main)
            .arm(arm)
            .animations(animations)
            .arm_animations(arm_animations)
            .textures(textures)
            .roulette(roulette)
            .controllers(controllers)
            .layout(layout)
            .build();
        Ok((pack, diagnostics))
    }

    /// The default texture's path: the one whose file stem is `default_texture`, else the
    /// first.
    #[must_use]
    pub fn texture(&self) -> &str {
        let named =
            self.properties.default_texture.as_deref().and_then(|stem| {
                self.textures.iter().find(|path| {
                    Path::new(path).file_stem().and_then(|s| s.to_str())
                        == Some(stem)
                })
            });
        named
            .or_else(|| self.textures.first())
            .map_or("", String::as_str)
    }

    /// Loads the pack in folder `root`, including optional model-local sound names.
    pub fn read_dir(root: &Path) -> Result<(Self, Diagnostics), PackError> {
        let source = Source::Folder(root.to_owned());
        let manifest = Manifest::parse(&source.manifest()?)?;
        let model = manifest.load(&source, ModelRead::Inspect, None)?;
        Ok((model.pack, model.diagnostics))
    }
}
