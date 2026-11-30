//! Ore replacement inside stone.

use std::ops::RangeInclusive;

use glam::IVec3;
use typed_builder::TypedBuilder;
use voxel_block::BlockId;

use crate::hash::ColumnHash;
use crate::{OreConfig, TerrainGenerator};

/// A registered ore and the numeric inputs needed to sample it in the hot path.
#[derive(Clone, Debug, PartialEq, TypedBuilder)]
pub(crate) struct OreRule {
    block: BlockId,
    heights: RangeInclusive<i32>,
    chance: f32,
    /// Pre-rotated as in the original index-based placement algorithm.
    salt: u32,
}

impl From<(&OreConfig, BlockId)> for OreRule {
    /// Resolves the stable placement salt once when a pack is loaded.
    fn from((ore, block): (&OreConfig, BlockId)) -> Self {
        let salt = ore.salt.unwrap_or_else(|| {
            // FNV-1a over the canonical namespace:path is stable across registries and platforms.
            ore.block
                .to_string()
                .bytes()
                .fold(0x811c_9dc5, |hash, byte| {
                    (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193)
                })
        });
        Self::builder()
            .block(block)
            .heights(ore.min_y..=ore.max_y)
            .chance(ore.chance)
            .salt(salt.rotate_left(20))
            .build()
    }
}

impl OreRule {
    /// Samples this rule at a stone cell using its own placement salt.
    fn sample(&self, seed: i32, cell: IVec3) -> Option<BlockId> {
        if !self.heights.contains(&cell.y) {
            return None;
        }
        let salt = cell.y.cast_unsigned() ^ self.salt;
        (ColumnHash::new(seed, cell.x, cell.z, salt).unit() < self.chance)
            .then_some(self.block)
    }
}

impl TerrainGenerator {
    /// Ore to place at stone cell `cell`, if any rule fires there.
    pub(crate) fn ore_at(&self, cell: IVec3) -> Option<BlockId> {
        // List order only breaks ties between matching rules.
        self.ids
            .ores
            .iter()
            .find_map(|ore| ore.sample(self.config.seed, cell))
    }
}
