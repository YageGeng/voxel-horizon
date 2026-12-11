//! `ysm.json` (spec 2) as authored; only the parts this runtime reads.

use serde::Deserialize;
use serde_json::{Map, Value as Json};

/// The index file.
#[derive(Debug, Deserialize)]
pub(super) struct ManifestFile {
    /// Format revision; only 2 is read.
    pub spec: u32,
    /// Who made the model and under what terms.
    #[serde(default)]
    pub metadata: MetadataFile,
    /// Model settings.
    #[serde(default)]
    pub properties: PropertiesFile,
    /// What the pack contains.
    pub files: FilesFile,
}

/// The model's credits, read leniently: community packs vary in shape here.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(super) struct MetadataFile {
    /// Display name.
    pub name: String,
    /// A line shown under the name.
    pub tips: String,
    /// Authors: objects with a `name`, or plain strings.
    pub authors: Vec<Json>,
    /// The licence: an object with a `type`, or a plain string.
    pub license: Json,
}

/// YSM's default render scale.
const DEFAULT_SCALE: f32 = 0.7;

/// Model settings; absent fields take YSM's defaults.
#[derive(Debug, Deserialize)]
#[serde(default)]
pub(super) struct PropertiesFile {
    /// Horizontal render scale.
    pub width_scale: f32,
    /// Vertical render scale.
    pub height_scale: f32,
    /// The texture shown by default, by file stem.
    pub default_texture: Option<String>,
    /// Whether a timeline key's lines run as one program.
    pub merge_multiline_expr: bool,
    /// The YSM version the model was made for.
    pub origin_ver: Option<String>,
    /// The roulette's top wheel: slot key → label.
    pub extra_animation: Map<String, Json>,
    /// The roulette's sub-wheels.
    pub extra_animation_classify: Vec<Json>,
    /// The roulette's config buttons.
    pub extra_animation_buttons: Vec<Json>,
}

impl Default for PropertiesFile {
    /// YSM's defaults.
    fn default() -> Self {
        Self {
            width_scale: DEFAULT_SCALE,
            height_scale: DEFAULT_SCALE,
            default_texture: None,
            merge_multiline_expr: false,
            origin_ver: None,
            extra_animation: Map::new(),
            extra_animation_classify: Vec::new(),
            extra_animation_buttons: Vec::new(),
        }
    }
}

impl PropertiesFile {
    /// Whether the model asks for YSM 2.x semantics: `origin_ver` below 3. Models that name
    /// no version get the current semantics.
    pub fn legacy(&self) -> bool {
        let major = self
            .origin_ver
            .as_deref()
            .and_then(|version| version.split('.').next())
            .and_then(|major| major.trim().parse::<u32>().ok());
        major.is_some_and(|major| major < 3)
    }
}

/// The pack's contents.
#[derive(Debug, Deserialize)]
pub(super) struct FilesFile {
    /// The player model.
    pub player: PlayerFile,
    /// Optional model-relative directory of Molang functions and event handlers.
    #[serde(default)]
    pub function_path: Json,
    /// Optional model-relative directory of locale JSON files.
    #[serde(default)]
    pub language_path: Json,
    /// Optional model-relative directory of Ogg clips.
    #[serde(default)]
    pub sound_path: Json,
}

/// The player model's files.
#[derive(Debug, Deserialize)]
pub(super) struct PlayerFile {
    /// Geometry by role: `main` and the first-person `arm`.
    pub model: Map<String, Json>,
    /// Animation files by role, in file order.
    #[serde(default)]
    pub animation: Map<String, Json>,
    /// Textures: paths, or objects whose `uv` is the path.
    #[serde(default)]
    pub texture: Vec<Json>,
    /// Bedrock animation controller files, in the order they load.
    #[serde(default)]
    pub animation_controllers: Vec<Json>,
}

impl PlayerFile {
    /// The controller file paths.
    pub fn controllers(&self) -> impl Iterator<Item = &str> {
        self.animation_controllers.iter().filter_map(Json::as_str)
    }

    /// The texture paths: each entry's string, or its object's `uv`.
    pub fn textures(&self) -> impl Iterator<Item = &str> {
        self.texture.iter().filter_map(|entry| {
            entry
                .as_str()
                .or_else(|| entry.get("uv").and_then(Json::as_str))
        })
    }
}
