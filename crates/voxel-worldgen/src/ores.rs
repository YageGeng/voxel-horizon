//! Ore replacement inside stone.

use glam::IVec3;
use voxel_block::BlockId;

use crate::TerrainGenerator;
use crate::hash::ColumnHash;

impl TerrainGenerator {
    /// Ore to place at stone cell `cell`, if any rule fires there.
    pub(crate) fn ore_at(&self, cell: IVec3) -> Option<BlockId> {
        let seed = self.config.seed;
        self.ids
            .ores
            .iter()
            .zip(0u32..)
            .find(|((_, ore), index)| {
                (ore.min_y..=ore.max_y).contains(&cell.y) && {
                    // Salt mixes height and ore index into the column hash.
                    let salt = cell.y.cast_unsigned() ^ index.rotate_left(20);
                    ColumnHash::new(seed, cell.x, cell.z, salt).unit()
                        < ore.chance
                }
            })
            .map(|((id, _), _)| *id)
    }
}
