//! `ysm.json` (spec 2) as authored; only the parts this runtime reads.

use serde::Deserialize;
use serde_json::{Map, Value as Json};

/// The index file.
#[derive(Debug, Deserialize)]
pub(super) struct ManifestFile {
    /// Format revision; only 2 is read.
    pub spec: u32,
    /// Model settings.
    #[serde(default)]
    pub properties: PropertiesFile,
    /// What the pack contains.
    pub files: FilesFile,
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
}

impl PlayerFile {
    /// The texture paths: each entry's string, or its object's `uv`.
    pub fn textures(&self) -> impl Iterator<Item = &str> {
        self.texture.iter().filter_map(|entry| {
            entry
                .as_str()
                .or_else(|| entry.get("uv").and_then(Json::as_str))
        })
    }
}
