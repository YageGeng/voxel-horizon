//! Loose stones scattered in small seeded clusters over dry ground: rocks anywhere, flint
//! only on the shore.
use glam::{IVec2, IVec3};
use voxel_block::BlockId;

use super::{Footprint, Meadow};
use crate::{LooseBlocks, TerrainGenerator, hash::ColumnHash, surface::Column};

/// Scatters the stones of one horizontal tile, borrowing its finished columns.
#[derive(typed_builder::TypedBuilder)]
pub(crate) struct LooseTile<'a> {
    g: &'a TerrainGenerator,
    blocks: &'a LooseBlocks<BlockId>,
    columns: &'a [Column; 1024],
    /// The tile's first column, a multiple of the cell size on both axes.
    origin: IVec2,
}

impl LooseTile<'_> {
    /// Edge of the cells that each hold at most one cluster per kind of stone.
    const CELL: i32 = 8;
    /// The neighbours a cluster grows into from its centre.
    const DIRS: [IVec2; 4] = [IVec2::X, IVec2::Y, IVec2::NEG_X, IVec2::NEG_Y];

    /// Merges the seeded stones with surface vegetation. Protected plants win over
    /// stones, and flint wins over rock wherever their clusters overlap.
    pub(crate) fn populate(&self, protected: &Footprint, meadow: &mut Meadow) {
        let mut stones = Footprint::default();
        let mut flint = Footprint::default();
        let blocks = self.blocks;
        for (stone, chance, salt, shore_only) in [
            (blocks.rock, blocks.rock_chance, 0x726f_636b, false),
            (blocks.flint, blocks.flint_chance, 0x666c_696e, true),
        ] {
            if chance == 0. || stone == BlockId::AIR {
                continue;
            }
            for cz in (0..32).step_by(Self::CELL as usize) {
                for cx in (0..32).step_by(Self::CELL as usize) {
                    let corner = IVec2::new(cx, cz);
                    for spot in self.cluster(corner, chance, salt) {
                        // The cluster stays inside its 8x8 cell, even at the tile edge.
                        let index =
                            (spot.x + spot.y * 32).cast_unsigned() as usize;
                        let column = self
                            .columns
                            .get(index)
                            .expect("cluster stays within its tile");
                        if column.land.water.is_some()
                            || shore_only && !column.land.shore
                            || !self.g.ids.ground_supports.contains(&column.top)
                        {
                            continue;
                        }
                        stones.insert(index);
                        if shore_only {
                            flint.insert(index);
                        }
                    }
                }
            }
        }
        if stones.is_empty() {
            return;
        }
        let stone_at = |index| {
            if flint.contains(index) {
                blocks.flint
            } else {
                blocks.rock
            }
        };
        // Both generators place at surface height + 1. A column therefore identifies
        // exactly one site, even on slopes that cross a vertical chunk boundary.
        for site in &mut meadow.sites {
            // LocalPos packs each horizontal layer contiguously in row-major order.
            let index = usize::from(site.index) % self.columns.len();
            if stones.remove(index) && !protected.contains(index) {
                site.id = stone_at(index);
            }
        }
        for index in stones.marked() {
            let column =
                self.columns.get(index).expect("bit indexes a tile column");
            let cell = IVec3::new(
                self.origin.x + (index % 32) as i32,
                column.land.height + 1,
                self.origin.y + (index / 32) as i32,
            );
            meadow.record(cell, stone_at(index));
        }
    }

    /// The tile-local columns of the cluster seeded in the cell at tile-local `corner`, if
    /// the cell holds one: a centre two to five columns in, then up to two neighbours, so
    /// every stone stays one to six columns inside its cell.
    fn cluster(
        &self,
        corner: IVec2,
        chance: f32,
        salt: u32,
    ) -> impl Iterator<Item = IVec2> {
        let cell = (self.origin + corner).div_euclid(IVec2::splat(Self::CELL));
        let h = ColumnHash::new(self.g.config.seed, cell.x, cell.y, salt);
        let bits = h.0;
        let count = if h.unit() < chance {
            1 + (bits >> 16) % 3
        } else {
            0
        } as usize;
        let centre = corner
            + IVec2::new(2 + (bits % 4) as i32, 2 + ((bits >> 8) % 4) as i32);
        // The neighbours start from a seeded direction and go round.
        let around = Self::DIRS
            .into_iter()
            .cycle()
            .skip(((bits >> 20) % 4) as usize)
            .map(move |dir| centre + dir);
        std::iter::once(centre).chain(around).take(count)
    }
}
