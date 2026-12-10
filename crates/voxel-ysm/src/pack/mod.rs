//! YSM model packs (`ysm.json` spec 2): the index lists the files, and building compiles
//! them into one [`Pack`]. Reading bytes is the caller's job, so the engine's asset loader
//! and plain folders share this code.

mod file;

use std::collections::{BTreeSet, HashMap};
use std::fmt::Write as _;
use std::path::Path;

use serde_json::Value as Json;
use typed_builder::TypedBuilder;

use crate::animation::{
    AnimationError, AnimationSet, BadExpression, CompileCtx,
};
use crate::geometry::{Geometry, GeometryError};
use crate::molang::VariableLayout;
use file::ManifestFile;

/// How many bad expressions a summary names.
const SUMMARY_PLACES: usize = 5;

/// The animation role that drives the first-person arm model.
const FP_ARM: &str = "fp_arm";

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
    /// A file that cannot be read from disk.
    #[error("{file}: {source}")]
    Io {
        /// The file.
        file: String,
        /// Why.
        source: std::io::Error,
    },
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

    /// The player files the index names, relative to the pack root: models, then
    /// animations, then textures.
    #[must_use]
    pub fn files(&self) -> Vec<String> {
        let player = &self.0.files.player;
        let paths = player.model.values().chain(player.animation.values());
        paths
            .filter_map(Json::as_str)
            .chain(player.textures())
            .map(str::to_owned)
            .collect()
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
}

impl Diagnostics {
    /// One line describing the problems, if there are any.
    #[must_use]
    pub fn summary(&self) -> Option<String> {
        if self.bad.is_empty() && self.unknown.is_empty() {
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
        Some(summary)
    }
}

/// A loaded player model.
#[derive(Debug, TypedBuilder)]
pub struct Pack {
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
    /// Slots of every `v.*` variable the programs use.
    pub layout: VariableLayout,
}

impl Pack {
    /// Builds the pack `manifest` describes from `files` (pack-relative path → bytes).
    /// Textures are not read here.
    pub fn build(
        manifest: Manifest,
        files: &HashMap<String, Vec<u8>>,
    ) -> Result<(Self, Diagnostics), PackError> {
        let Manifest(index) = manifest;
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
        let textures = player.textures().map(str::to_owned).collect();
        let pack = Self::builder()
            .properties(properties)
            .main(main)
            .arm(arm)
            .animations(animations)
            .arm_animations(arm_animations)
            .textures(textures)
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

    /// Loads the pack in folder `root`, reading every JSON file its index names.
    pub fn read_dir(root: &Path) -> Result<(Self, Diagnostics), PackError> {
        let read = |file: &str| {
            std::fs::read(root.join(file)).map_err(|source| PackError::Io {
                file: file.to_owned(),
                source,
            })
        };
        let manifest = Manifest::parse(&read("ysm.json")?)?;
        let mut files = HashMap::new();
        for file in manifest.files() {
            if file.ends_with(".json") {
                let bytes = read(&file)?;
                files.insert(file, bytes);
            }
        }
        Self::build(manifest, &files)
    }
}
