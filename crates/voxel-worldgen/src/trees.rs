//! Trees placed per column so that they cross chunk borders seamlessly.

use glam::IVec3;
use voxel_block::BlockId;
use voxel_chunk::{Chunk, ChunkPos};

use crate::hash::ColumnHash;
use crate::{Biome, TerrainGenerator, TreeBlocks};

/// A tree rooted on the ground cell `root`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Tree {
    /// Grass cell under the trunk.
    pub(crate) root: IVec3,
    /// Trunk length in blocks above the root.
    pub(crate) trunk: i32,
    /// Trunk and canopy states of the tree's species.
    pub(crate) blocks: TreeBlocks<BlockId>,
    /// Hash driving the canopy shape.
    hash: ColumnHash,
}

/// All roots reaching one horizontal tile and the vertical chunks any of them can touch.
pub(crate) struct Canopy {
    roots: Vec<Tree>,
    layers: u16,
}

impl From<Vec<Tree>> for Canopy {
    /// Marks both ends of each tree, whose height fits within two consecutive chunk layers.
    fn from(roots: Vec<Tree>) -> Self {
        let mut layers = 0;
        for tree in &roots {
            for y in [tree.root.y + 1, tree.root.y + tree.trunk + Tree::CROWN] {
                layers |= 1 << (y.div_euclid(Chunk::SIZE) - ChunkPos::MIN_Y);
            }
        }
        Self { roots, layers }
    }
}

impl Canopy {
    /// Skips the full root list when this vertical chunk lies outside every tree.
    pub(crate) fn roots(&self, chunk_y: i32) -> &[Tree] {
        if self.layers & (1 << (chunk_y - ChunkPos::MIN_Y)) == 0 {
            &[]
        } else {
            &self.roots
        }
    }
}

impl TerrainGenerator {
    /// Writes the tile's cached canopy, clipping it to this vertical chunk.
    pub(crate) fn place_trees(
        &self,
        pos: ChunkPos,
        tile: &crate::surface::TerrainTile,
        chunk: &mut Chunk,
    ) {
        let origin = pos.origin();
        for &tree in tile.canopy.roots(pos.0.y) {
            let dy = tree.root.y - origin.y;
            if dy + tree.trunk + Tree::CROWN < 0 || dy + 1 >= Chunk::SIZE {
                continue;
            }
            for (cell, trunk) in tree.cells() {
                let (owner, local) = ChunkPos::from_world(cell);
                if owner != pos {
                    continue;
                }
                if trunk {
                    chunk.set(local, tree.blocks.log);
                } else if chunk.get(local) == BlockId::AIR {
                    chunk.set(local, tree.blocks.leaves);
                }
            }
        }
    }
}

impl Tree {
    pub(crate) const CROWN: i32 = 2;
    /// Share of forest trees that are birches, as in the vanilla forest biome.
    const FOREST_BIRCH: f32 = 0.2;

    /// Places roots according to local canopy density, picks the species from the root's
    /// biome and clips crowns at the world ceiling.
    pub(crate) fn at(
        g: &TerrainGenerator,
        x: i32,
        z: i32,
        climate: Option<(Biome, f32)>,
        ground: impl FnOnce(Biome) -> Option<i32>,
    ) -> Option<Self> {
        let hash = ColumnHash::new(g.config.seed, x, z, 0x7e3e);
        // A configured probability of one remains useful for fully wooded content packs.
        let p = g.config.tree_chance;
        let grows = |density: f32| p >= 1. || hash.unit() < p * density;
        // A border column normally has no cached climate. Reject most seeds before sampling it.
        let (biome, density) = match climate {
            Some(climate) => climate,
            None if grows(TerrainGenerator::MAX_TREE_DENSITY) => {
                g.vegetation(x, z)
            },
            None => return None,
        };
        if !grows(density) {
            return None;
        }
        // Hydrology at a neighboring root is needed only after its density roll succeeds.
        let height = ground(biome)?;
        // A hash of its own keeps every tree that stays the default species unchanged.
        let birch = g.ids.birch.filter(|_| {
            biome == Biome::Forest
                && ColumnHash::new(g.config.seed, x, z, 0xb12c).unit()
                    < Self::FOREST_BIRCH
        });
        // Vanilla grows oak trunks of 4 to 6 blocks and birch trunks of 5 to 7.
        let (blocks, shortest) =
            birch.map_or((g.ids.oak, 4), |birch| (birch, 5));
        let trunk = shortest + (hash.0 >> 32).rem_euclid(3) as i32;
        (height + trunk + Self::CROWN < 256).then_some(Self {
            root: IVec3::new(x, height, z),
            trunk,
            blocks,
            hash,
        })
    }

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
                        if trimmed || on_trunk {
                            return None;
                        }
                        // A canopy ends at the last representable world column.
                        self.root
                            .checked_add(IVec3::new(dx, dy, dz))
                            .map(|cell| (cell, false))
                    })
                })
            });
        trunk.chain(leaves)
    }
}
