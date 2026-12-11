//! Content-addressed player model distribution and public presentation state.

use crate::{Tick, WireItemStack};
use serde::{Deserialize, Serialize};
use typed_builder::TypedBuilder;

pub const MAX_YSM_CHUNK_BYTES: usize = 256 * 1024;
pub const MAX_YSM_PACK_BYTES: usize = 32 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
pub struct PackHash(pub [u8; 32]);

impl PackHash {
    /// Formats a digest as a path-safe lower-case cache key.
    pub fn to_hex(&self) -> String {
        blake3::Hash::from(self.0).to_hex().to_string()
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, TypedBuilder)]
pub struct YsmPackEntry {
    pub model_id: String,
    pub pack_hash: PackHash,
    pub byte_len: u32,
    pub textures: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub enum ConfigValueWire {
    Float(f32),
    Bool(bool),
    Int(i32),
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, TypedBuilder)]
pub struct PlayerAppearanceWire {
    pub model: String,
    pub texture: String,
    #[builder(default)]
    pub config_values: Vec<(String, ConfigValueWire)>,
}

impl Default for PlayerAppearanceWire {
    /// Restores the built-in appearance for new players and older checkpoints.
    fn default() -> Self {
        Self::builder()
            .model("default".into())
            .texture(String::new())
            .build()
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, TypedBuilder)]
pub struct RemoteActionState {
    #[builder(default)]
    pub main_hand: Option<WireItemStack>,
    #[builder(default)]
    pub off_hand: Option<WireItemStack>,
    #[builder(default)]
    pub swing_tick: Option<Tick>,
    #[builder(default)]
    pub extra_anim: Option<(String, Tick, bool)>,
    #[builder(default)]
    pub knapping: bool,
}
