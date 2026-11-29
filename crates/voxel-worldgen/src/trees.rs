//! Trees placed per column so that they cross chunk borders seamlessly.

use glam::IVec3;
use voxel_block::BlockId;
use voxel_chunk::{Chunk, ChunkPos};

use crate::hash::ColumnHash;
use crate::{Biome, TerrainGenerator};

/// A tree rooted on the ground cell `root`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Tree {
    /// Grass cell under the trunk.
    pub(crate) root: IVec3,
    /// Trunk length in blocks above the root.
    pub(crate) trunk: i32,
    /// Hash driving the canopy shape.
    hash: ColumnHash,
}

/// Writes trees touching a chunk into it.
pub(crate) struct TreePlacer<'a> {
    pub(crate) generator: &'a TerrainGenerator,
}

impl TreePlacer<'_> {
    /// Canopy reach from the trunk; also the scan margin around a chunk.
    const REACH: i32 = 2;

    /// Hash salt for tree decisions.
    const TREE_SALT: u32 = 0x7e3e;

    /// The tree rooted in column (`x`, `z`), if one grows there.
    pub(crate) fn tree_at(&self, x: i32, z: i32) -> Option<Tree> {
        let g = self.generator;
        let hash = ColumnHash::new(g.config.seed, x, z, TreePlacer::TREE_SALT);
        // Cheap hash test first; noise only for the rare candidates.
        if hash.unit() >= g.config.tree_chance || g.biome(x, z) != Biome::Plains
        {
            return None;
        }
        let h = g.surface_height(x, z);
        let trunk = 4 + (hash.0 >> 32).rem_euclid(3) as i32;
        let fits = h < g.config.snow_line && h + trunk + Tree::CROWN < 256;
        fits.then_some(Tree {
            root: IVec3::new(x, h, z),
            trunk,
            hash,
        })
    }

    /// Writes every trunk and leaf cell of nearby trees that falls
    /// inside chunk `pos`. Leaves only fill air and trunks overwrite, so
    /// the result does not depend on the order trees are visited.
    pub(crate) fn place_into(&self, pos: ChunkPos, chunk: &mut Chunk) {
        let origin = pos.origin();
        let ids = &self.generator.ids;
        for x in origin.x - TreePlacer::REACH
            ..origin.x + Chunk::SIZE + TreePlacer::REACH
        {
            for z in origin.z - TreePlacer::REACH
                ..origin.z + Chunk::SIZE + TreePlacer::REACH
            {
                let Some(tree) = self.tree_at(x, z) else {
                    continue;
                };
                let bottom = tree.root.y + 1;
                let top = tree.root.y + tree.trunk + Tree::CROWN;
                if top < origin.y || bottom >= origin.y + Chunk::SIZE {
                    continue;
                }
                for (cell, trunk) in tree.cells() {
                    let (cell_chunk, local) = ChunkPos::from_world(cell);
                    if cell_chunk != pos {
                        continue;
                    }
                    if trunk {
                        chunk.set(local, ids.log);
                    } else if chunk.get(local) == BlockId::AIR {
                        chunk.set(local, ids.leaves);
                    }
                }
            }
        }
    }
}

impl Tree {
    /// Leaves extend this far above the trunk top.
    const CROWN: i32 = 2;

    /// Cells of the tree, each flagged `true` for trunk.
    ///
    /// Two 5×5 leaf layers around the trunk top (corners randomly
    /// trimmed), then two 3×3 layers above it.
    fn cells(self) -> impl Iterator<Item = (IVec3, bool)> {
        let trunk =
            (1..=self.trunk).map(move |dy| (self.root + IVec3::Y * dy, true));
        let leaves =
            (self.trunk - 1..=self.trunk + Tree::CROWN).flat_map(move |dy| {
                let r: i32 = if dy < self.trunk + 1 { 2 } else { 1 };
                (-r..=r).flat_map(move |dx| {
                    (-r..=r).filter_map(move |dz| {
                        let corner = dx.abs() == r && dz.abs() == r;
                        // One hash bit per corner and layer decides trimming.
                        let bit = (dy * 4
                            + (dx.signum() + 1)
                            + (dz.signum() + 1) * 2)
                            .rem_euclid(64);
                        let trimmed = corner && (self.hash.0 >> bit) & 1 == 1;
                        let on_trunk = dx == 0 && dz == 0 && dy <= self.trunk;
                        (!trimmed && !on_trunk).then_some((
                            self.root + IVec3::new(dx, dy, dz),
                            false,
                        ))
                    })
                })
            });
        trunk.chain(leaves)
    }
}
