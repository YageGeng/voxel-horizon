//! Multiplayer wire types and transport-independent codecs.

mod appearance;
pub use appearance::*;
mod biomes;
pub use biomes::PackedBiomes;
mod chunk;
mod column;
mod frame;
mod messages;

pub use chunk::*;
pub use column::*;
pub use frame::*;
pub use messages::*;
pub use voxel_core::PlayerId;

use serde::{Deserialize, Serialize};
use voxel_block::{BlockId, BlockRegistry};

/// Version sixteen adds ordered, server-owned landmark replacements outside column interest.
/// Version seventeen expands the fixed WeatherSync payload from 5×5 to 11×11 cells.
/// Version eighteen adds SetOverlay for replanting aquatic species into existing water.
/// Version nineteen delivers private ground pickup receipts after inventory sync.
/// Version twenty includes the remaining feeding cooldown on each reliable wildlife
/// baseline, independently of short meal playback and lossy movement snapshots.
/// Version twenty-one assumes chunk layers 0..32 (block Y 0..1024) on both ends.
pub const PROTOCOL_VERSION: u32 = 21;

/// Declares a scalar wire identity without permitting accidental ID conversions.
macro_rules! wire_id {
    ($name:ident, $scalar:ty, $doc:literal) => {
        #[doc = $doc]
        #[derive(
            Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize,
        )]
        pub struct $name(pub $scalar);
    };
}

wire_id!(SessionId, u64, "Server-assigned connection session.");
wire_id!(NetEntityId, u64, "Stable replicated entity identity.");
wire_id!(
    ChunkEpoch,
    u64,
    "Generation of a client's chunk subscription."
);
wire_id!(Tick, u64, "Authoritative simulation tick.");
wire_id!(InputSeq, u32, "Client pose sequence number.");

/// Fingerprint of the session's block state mapping, items and shared rules.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
pub struct ContentDigest(pub [u8; 32]);

impl ContentDigest {
    /// Bind the registry mapping to the pack's canonical rule and terrain identity.
    #[must_use]
    pub fn with_rules(self, rules: [u8; 32]) -> Self {
        let mut hash =
            blake3::Hasher::new_derive_key("Voxel Horizon session content v1");
        hash.update(&self.0);
        hash.update(&rules);
        Self(*hash.finalize().as_bytes())
    }

    /// Both namespaces use numeric wire IDs. Sorting names would hide a swapped pair.
    pub fn from_registry(
        blocks: &BlockRegistry,
        item_names: impl IntoIterator<Item = impl AsRef<str>>,
    ) -> Self {
        let items: Vec<_> = item_names.into_iter().collect();
        let mut hash = blake3::Hasher::new();
        // Counts separate the two namespaces; byte lengths separate adjacent UTF-8 names.
        hash.update(&(blocks.state_count() as u64).to_le_bytes());
        for index in 0..blocks.state_count() {
            let name = blocks.state_name(BlockId(index as u16));
            hash.update(&(name.len() as u64).to_le_bytes());
            hash.update(name.as_bytes());
        }
        hash.update(&(items.len() as u64).to_le_bytes());
        for item in items {
            let name = item.as_ref();
            hash.update(&(name.len() as u64).to_le_bytes());
            hash.update(name.as_bytes());
        }
        Self(*hash.finalize().as_bytes())
    }
}
