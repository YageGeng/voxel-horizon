//! Habitat-dependent plant choices for a finished horizontal terrain tile.
use glam::{I64Vec2, IVec2, IVec3};
use voxel_block::BlockId;

use super::Meadow;
use crate::{
    HabitatBlocks, MeadowBlocks, TerrainGenerator, WaterBody, hash::ColumnHash,
    surface::Column, trees::Tree,
};

/// A transient bit for each of the 1024 columns; local indices are row-major in X then Z.
#[derive(Default)]
pub(crate) struct Footprint([u32; 32]);

impl Footprint {
    /// Sets a local column using the same ordering as TerrainTile.
    pub(crate) fn insert(&mut self, index: usize) {
        if let Some(row) = self.0.get_mut(index / 32) {
            *row |= 1 << (index % 32);
        }
    }

    /// Avoids all habitat work on tiles without any supported ground.
    pub(crate) fn is_empty(&self) -> bool {
        self.0.iter().all(|row| *row == 0)
    }

    /// Enumerates only set bits, in the same row-major order as the terrain columns.
    pub(super) fn marked(self) -> impl Iterator<Item = usize> {
        self.0.into_iter().enumerate().flat_map(|(z, mut row)| {
            std::iter::from_fn(move || {
                if row == 0 {
                    return None;
                }
                let bit = row.trailing_zeros() as usize;
                row &= row - 1;
                Some(z * 32 + bit)
            })
        })
    }

    /// Tests membership without rebuilding an iterator over the other marked cells.
    pub(super) fn contains(&self, index: usize) -> bool {
        self.0
            .get(index / 32)
            .is_some_and(|row| row & (1 << (index % 32)) != 0)
    }

    /// Removes a column and reports whether it was marked.
    pub(super) fn remove(&mut self, index: usize) -> bool {
        let Some(row) = self.0.get_mut(index / 32) else {
            return false;
        };
        let bit = 1 << (index % 32);
        let marked = *row & bit != 0;
        *row &= !bit;
        marked
    }
}

/// Samples ground cover with borrowed tile data; the footprint masks disappear after generation.
#[derive(typed_builder::TypedBuilder)]
pub(crate) struct HabitatTile<'a> {
    g: &'a TerrainGenerator,
    roles: &'a HabitatBlocks<BlockId>,
    columns: &'a [Column; 1024],
    origin: IVec2,
}

impl HabitatTile<'_> {
    /// Places habitat cover and returns the flower and reed sites that take priority over stones.
    pub(crate) fn populate(
        &self,
        eligible: Footprint,
        trees: &[Tree],
        meadow: &mut Meadow,
    ) -> Footprint {
        let shade = self.shade(trees);
        let flowers = self.flowers();
        // Different habitat roles may use the same block, so protect selected sites by column.
        let mut protected = Footprint::default();
        for index in eligible.marked() {
            // Visit only dry unoccupied ground and leave water, bare shores and mountains untouched.
            let column =
                self.columns.get(index).expect("bit indexes a tile column");
            let cell = IVec3::new(
                self.origin.x + (index % 32) as i32,
                column.land.height + 1,
                self.origin.y + (index / 32) as i32,
            );
            let hash = ColumnHash::new(
                self.g.config.seed,
                cell.x,
                cell.z,
                0x6861_6269,
            );
            let roll = hash.unit();
            // River reeds and unshaded flowers do not depend on the grass cover noise.
            if roll < 0.66
                && column.land.shore
                && column.land.cave.is_none()
                && self.reed_patch(cell.x, cell.z)
                && self.freshwater_near(cell)
            {
                meadow.record(cell, self.roles.reed);
                protected.insert(index);
                continue;
            }
            let shaded = shade.contains(index);
            // Reserve the highest four percent of shaded rolls for fallen wood. These cells
            // would otherwise be bare, so existing fern, reed and flower sites stay put.
            if shaded
                && roll >= 0.96
                && let Some(branch) = self.roles.fallen_branch
                && self.g.ids.ground_supports.contains(&column.top)
            {
                meadow.record(cell, branch);
                continue;
            }
            if !shaded && flowers.contains(index) {
                meadow.record(cell, self.roles.flower);
                protected.insert(index);
                continue;
            }
            if !shaded
                && !column.land.shore
                && let Some(flora) = &self.roles.meadow
            {
                if let Some(plant) = self.open_meadow(cell, hash, flora) {
                    meadow.record(cell, plant);
                }
                continue;
            }

            // Crown shade, banks and packs without a mixed meadow keep their sparse cover.
            let (base, gain) =
                if shaded { (0.07, 0.13) } else { (0.018, 0.22) };
            if roll >= base + gain {
                continue;
            }
            let cover =
                (self.g.noise.meadow(cell.x, cell.z) + 0.46).clamp(0., 1.);
            if roll >= base + gain * cover {
                continue;
            }
            let plant = if shaded {
                self.roles.fern
            } else {
                // Independent low bits choose heights within the shared grassy patch.
                let shape = hash.0 & 15;
                if cover > 0.68 && shape < 3 {
                    self.roles.seed_grass
                } else if shape < 5 {
                    self.roles.tall_grass
                } else {
                    self.roles.short_grass
                }
            };
            meadow.record(cell, plant);
        }
        protected
    }

    /// Broad openings and finer stands vary independently, leaving bare soil between drifts of flowers.
    fn open_meadow(
        &self,
        cell: IVec3,
        hash: ColumnHash,
        flora: &MeadowBlocks<BlockId>,
    ) -> Option<BlockId> {
        let [x, z] = [cell.x, cell.z].map(Self::meadow_axis);
        let cover = self.g.noise.meadow(x, z);
        let chance = (0.96 + 0.70 * cover).clamp(0.18, 0.97);
        if hash.unit() >= chance {
            return None;
        }
        // Low hash bits choose individuals without coupling their height to the occupancy roll.
        let shape = hash.0 & 15;
        Some(match shape {
            0..=5 => self.roles.short_grass,
            6..=7 => self.roles.tall_grass,
            8 if cover > 0. => self.roles.seed_grass,
            _ => {
                let stand = self.g.noise.meadow_stands(x, z);
                if stand > 0.48 && shape >= 13 {
                    flora.yarrow
                } else if stand > 0. {
                    flora.clover
                } else if stand < -0.34 {
                    flora.tussock
                } else {
                    self.roles.short_grass
                }
            }
        })
    }

    /// Mirrors the two grassland noise fields before their f32 inputs lose block-scale detail.
    fn meadow_axis(world: i32) -> i32 {
        const RADIUS: i64 = 1 << 20;
        // The central interval maps identically. Neighboring intervals share their endpoint,
        // so patches continue through folds. Only the fields repeat every 4 * RADIUS blocks;
        // individual plants and reserved sites still use the original world coordinates.
        let phase = (i64::from(world) + RADIUS).rem_euclid(4 * RADIUS);
        (RADIUS - (phase - 2 * RADIUS).abs()) as i32
    }

    /// Projects the inner crown onto nearby terrain, including trees rooted in neighboring tiles.
    fn shade(&self, trees: &[Tree]) -> Footprint {
        let mut shade = Footprint::default();
        for tree in trees
            .iter()
            .filter(|tree| tree.blocks.leaves != BlockId::AIR)
        {
            let root = IVec2::new(tree.root.x, tree.root.z) - self.origin;
            let crown = tree.root.y + tree.trunk;
            for dz in -Tree::CROWN..=Tree::CROWN {
                for dx in -Tree::CROWN..=Tree::CROWN {
                    // Trim all four outer corners: these can be missing on either foliage layer.
                    if dx.abs() == Tree::CROWN && dz.abs() == Tree::CROWN {
                        continue;
                    }
                    let p = root + IVec2::new(dx, dz);
                    if let Some(i) = Self::index(p)
                        && self.columns.get(i).is_some_and(|col| {
                            (2..=11).contains(&(crown - col.land.height))
                        })
                    {
                        shade.insert(i);
                    }
                }
            }
        }
        shade
    }

    /// Stamps 3–5 adjacent flowers per selected 15-block cell using a two-block halo.
    fn flowers(&self) -> Footprint {
        const RING: [IVec2; 8] = [
            IVec2::new(2, 0),
            IVec2::new(1, 2),
            IVec2::new(0, 1),
            IVec2::new(-2, 1),
            IVec2::new(-1, -1),
            IVec2::new(0, -2),
            IVec2::new(1, -1),
            IVec2::new(2, 1),
        ];
        let mut mask = Footprint::default();
        // Use wide integers so the halo never wraps between the two edges of the world.
        let origin = self.origin.as_i64vec2();
        let lo = (origin - 2).div_euclid(I64Vec2::splat(15));
        let hi = (origin + 33).div_euclid(I64Vec2::splat(15));
        for z in lo.y..=hi.y {
            for x in lo.x..=hi.x {
                let h = ColumnHash::new(
                    self.g.config.seed,
                    x as i32,
                    z as i32,
                    0x666c_6f72,
                );
                if h.unit() >= 0.52 {
                    continue;
                }
                let center = I64Vec2::new(
                    x * 15 + 2 + ((h.0 & 255) % 11) as i64,
                    z * 15 + 2 + (((h.0 >> 8) & 255) % 11) as i64,
                ) - origin;
                let center = center.as_ivec2();
                if let Some(i) = Self::index(center) {
                    mask.insert(i);
                }
                let start = ((h.0 >> 16) & 7) as usize;
                let count = 2 + ((h.0 >> 20) % 3) as usize;
                for j in 0..count {
                    // Walking the ring with an odd stride produces distinct offsets around the center.
                    if let Some(i) = Self::index(
                        center
                            + RING
                                .get((start + 3 * j) % 8)
                                .expect("eight ring offsets"),
                    ) {
                        mask.insert(i);
                    }
                }
            }
        }
        mask
    }

    /// Locates a small elliptical stand in a world-space nine-column cell, leaving some cells empty.
    fn reed_patch(&self, x: i32, z: i32) -> bool {
        let center = ColumnHash::new(
            self.g.config.seed,
            x.div_euclid(9),
            z.div_euclid(9),
            0x7265_6564,
        );
        if center.0 >> 61 == 0 {
            return false;
        }
        let dx = x.rem_euclid(9) - (3 + ((center.0 & 255) % 3) as i32);
        let dz = z.rem_euclid(9) - (3 + (((center.0 >> 8) & 255) % 3) as i32);
        // The jittered ellipse fits inside its coarse cell and can straddle any terrain tile edge.
        let (a, b) = if center.0 & (1 << 18) == 0 {
            (dx, dz)
        } else {
            (dz, dx)
        };
        4 * a * a + 6 * b * b <= 52
    }

    /// Only dry support close to visible freshwater and at its level can host reeds.
    fn freshwater_near(&self, cell: IVec3) -> bool {
        const OFFSETS: [IVec2; 12] = [
            IVec2::X,
            IVec2::NEG_X,
            IVec2::Y,
            IVec2::NEG_Y,
            IVec2::new(1, 1),
            IVec2::new(1, -1),
            IVec2::new(-1, 1),
            IVec2::new(-1, -1),
            IVec2::new(2, 0),
            IVec2::new(-2, 0),
            IVec2::new(0, 2),
            IVec2::new(0, -2),
        ];
        let world = IVec2::new(cell.x, cell.z);
        OFFSETS.into_iter().any(|offset| {
            let Some(p) = world.checked_add(offset) else {
                return false;
            };
            let local = world - self.origin + offset;
            // Interior candidates borrow finished columns; border points never build another terrain tile.
            let land = Self::index(local)
                .and_then(|i| self.columns.get(i))
                .map_or_else(
                    || self.g.landform(p.x, p.y),
                    |column| column.land,
                );
            if let Some((WaterBody::River | WaterBody::Lake, level)) =
                land.water
            {
                return land.cave.is_none()
                    && land.height < level
                    && (cell.y - 1 - level).abs() <= 1;
            }
            false
        })
    }

    /// Maps a tile-local column to its row-major index, discarding cells owned by other tiles.
    fn index(p: IVec2) -> Option<usize> {
        ((0..32).contains(&p.x) && (0..32).contains(&p.y))
            .then(|| (p.x + p.y * 32).cast_unsigned() as usize)
    }
}

#[cfg(test)]
mod tests {
    use super::HabitatTile;

    /// Adjacent world columns must stay adjacent in both noise fields even at a fold or wrap.
    #[test]
    fn meadow_noise_stays_continuous_at_folds_and_world_edges() {
        let radius = 1 << 20;
        for origin in [
            i32::MIN,
            -4 * radius - 1,
            -3 * radius - 1,
            -radius - 1,
            radius - 1,
            3 * radius - 1,
            4 * radius - 1,
            i32::MAX - 2,
        ] {
            let [left, center, right] =
                [origin, origin + 1, origin + 2].map(HabitatTile::meadow_axis);
            assert_eq!(
                (left.abs_diff(center), center.abs_diff(right)),
                (1, 1),
                "{origin}"
            );
        }
    }
}
