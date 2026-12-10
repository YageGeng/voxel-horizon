//! Immutable, column-indexed drainage networks for bounded watersheds.

mod domain;
mod drainage;
mod footprint;
mod graph;

use graph::Planner;
use std::collections::HashMap;

type Point = (i32, i32);

use crate::TerrainGenerator;
use crate::hydrology::{Landform, RiverCave, WORLD_BOTTOM, WaterBody};

/// Published terrain edits for one bounded watershed.
#[derive(Default)]
pub(crate) struct Basin {
    tiles: HashMap<Point, Box<BasinTile>>,
}

/// Compact geometry for a single 32-by-32 horizontal game chunk.
pub(crate) struct BasinTile([Mark; 1024]);

/// Published geometry uses world-bounded levels and small depths for each wet column.
#[derive(Default, Clone, Copy)]
enum Mark {
    #[default]
    Natural,
    Shore,
    Ledge(RiverCave),
    Wet(WaterBody, i16, u8),
    // Water level, depth and air clearance above the waterline.
    Passage(i16, u8, u8),
}

impl BasinTile {
    /// Supplies the actual wet footprint to adjacent valley tiles in local row-major order.
    pub(super) fn water_levels(
        &self,
    ) -> impl Iterator<Item = (usize, i16, bool)> + '_ {
        self.0
            .iter()
            .enumerate()
            .filter_map(|(i, mark)| match *mark {
                Mark::Wet(_, level, _) => Some((i, level, false)),
                Mark::Passage(level, ..) => Some((i, level, true)),
                _ => None,
            })
    }

    /// Applies the resolved wet bed or exposed shoreline to an original terrain sample.
    pub(crate) fn apply(&self, x: i32, z: i32, land: &mut Landform) {
        if land.water.is_some() {
            return;
        }
        let index =
            (x.rem_euclid(32) + 32 * z.rem_euclid(32)).unsigned_abs() as usize;
        match self.0.get(index) {
            Some(&Mark::Passage(level, depth, clearance)) => {
                land.water = Some((WaterBody::River, i32::from(level)));
                land.shore = false;
                land.cave = Some(RiverCave {
                    bed: (level - i16::from(depth)).max(WORLD_BOTTOM as i16),
                    ceiling: level + i16::from(clearance) + 1,
                });
            },
            Some(&Mark::Wet(kind, level, depth)) => {
                let level = i32::from(level);
                land.height = (level - i32::from(depth)).max(WORLD_BOTTOM);
                land.water = Some((kind, level));
                land.shore = false;
            },
            Some(&Mark::Ledge(cave)) => {
                land.cave = Some(cave);
                land.shore = false;
            },
            Some(Mark::Shore) => land.shore = true,
            _ => {},
        }
    }
}

impl Basin {
    /// Identifies the watershed containing this world column.
    pub(crate) fn owner(seed: i32, x: i32, z: i32) -> (i32, i32) {
        domain::owner(seed, x, z)
    }

    /// Plans and checks a drainage network against raw terrain.
    pub(crate) fn build(g: &TerrainGenerator, owner: (i32, i32)) -> Self {
        let result = Self::plan(
            g.config().seed,
            owner,
            g.ids.sea.map(|sea| sea.level),
            g.raw_sampler(),
        );
        tracing::debug!(
            "planned watershed {owner:?} for seed {} with geometry in {} horizontal chunks",
            g.config().seed,
            result.tiles.len()
        );
        result
    }

    /// Samples unmodified columns while constructing the immutable watershed.
    fn plan(
        seed: i32,
        owner: (i32, i32),
        level: Option<i32>,
        raw: impl Fn((i32, i32)) -> Landform,
    ) -> Self {
        let mut result = Self::default();
        if let Some(sea) = level {
            Planner::new(seed, owner, sea, raw).populate(&mut result);
            result.connect_outlets();
        }
        result
    }

    /// Retrieves all basin edits affecting this horizontal chunk with one lookup.
    pub(crate) fn tile(&self, x: i32, z: i32) -> Option<&BasinTile> {
        self.tiles
            .get(&(x.div_euclid(32), z.div_euclid(32)))
            .map(Box::as_ref)
    }

    /// Applies at most one published landform edit.
    pub(crate) fn apply(&self, x: i32, z: i32, surface: &mut Landform) {
        if let Some(tile) = self.tile(x, z) {
            tile.apply(x, z, surface);
        }
    }

    /// Merges intersecting reaches and their banks; terminal lake beds take precedence at the mouth.
    fn stamp(&mut self, p: Point, edit: Mark) {
        let tile = self
            .tiles
            .entry((p.0.div_euclid(32), p.1.div_euclid(32)))
            .or_insert_with(|| Box::new(BasinTile([Mark::Natural; 1024])));
        let index = (p.0.rem_euclid(32) + 32 * p.1.rem_euclid(32))
            .unsigned_abs() as usize;
        let Some(cell) = tile.0.get_mut(index) else {
            return;
        };
        match (*cell, edit) {
            (Mark::Wet(..) | Mark::Passage(..), Mark::Shore | Mark::Ledge(_))
            | (Mark::Ledge(_), Mark::Shore)
            | (Mark::Wet(WaterBody::Lake, ..), _) => {}
            (
                Mark::Wet(WaterBody::River, level, depth),
                Mark::Wet(WaterBody::River, new, d),
            )
            // At an incidental overlap the open river keeps its sky.
            | (
                Mark::Wet(WaterBody::River, level, depth),
                Mark::Passage(new, d, _),
            )
            | (
                Mark::Passage(level, depth, _),
                Mark::Wet(WaterBody::River, new, d),
            ) => {
                *cell =
                    Mark::Wet(WaterBody::River, level.min(new), depth.max(d));
            }
            (
                Mark::Passage(level, depth, clearance),
                Mark::Passage(new, d, c),
            ) => {
                *cell = Mark::Passage(
                    level.min(new),
                    depth.max(d),
                    clearance.min(c),
                );
            }
            (Mark::Wet(WaterBody::Ocean, ..), _) => {}
            _ => *cell = edit,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A deep tributary entering a low lake still has a solid riverbed inside the world.
    #[test]
    fn a_buried_river_keeps_its_bed_at_the_world_floor() {
        let mut basin = Basin::default();
        basin.stamp((0, 0), Mark::Passage(-127, 5, 3));
        let mut land = Landform::dry(-115);
        basin.apply(0, 0, &mut land);
        assert_eq!(land.cave.unwrap().bed, -128);
        assert_eq!(land.water, Some((WaterBody::River, -127)));
    }

    /// A bank one block above the floor can still contain a lake with a solid bed.
    #[test]
    fn the_lowest_valid_lake_has_one_water_layer() {
        let bank = WORLD_BOTTOM + 1;
        let basin = Basin::plan(17, (0, 0), Some(WORLD_BOTTOM), |_| {
            Landform::dry(bank)
        });
        let mut lake_cells = 0;
        for tile in basin.tiles.values() {
            for (i, mark) in tile.0.iter().enumerate() {
                if matches!(mark, Mark::Wet(WaterBody::Lake, ..)) {
                    let mut land = Landform::dry(bank);
                    tile.apply((i % 32) as i32, (i / 32) as i32, &mut land);
                    assert_eq!(land.water, Some((WaterBody::Lake, bank)));
                    assert_eq!(land.height, WORLD_BOTTOM);
                    lake_cells += 1;
                }
            }
        }
        assert!(lake_cells > 0);
    }

    /// Flat inland terrain leaves a closed lake and connected above-sea tributaries.
    #[test]
    fn flat_inland_component_has_wet_bed_and_closed_lake_shore() {
        let raw = |_| Landform::dry(70);
        let basin = Basin::plan(17, (0, 0), Some(48), raw);
        let mut lake = 0;
        let mut river = 0;
        for x in -128..640 {
            for z in -128..640 {
                let mut cell = raw((x, z));
                basin.apply(x, z, &mut cell);
                if let Some((body, level)) = cell.water {
                    assert!(cell.height < level && level > 48);
                    lake += usize::from(body == WaterBody::Lake);
                    river += usize::from(body == WaterBody::River);
                    for (dx, dz) in [(-1, 0), (1, 0), (0, -1), (0, 1)] {
                        let mut bank = raw((x + dx, z + dz));
                        basin.apply(x + dx, z + dz, &mut bank);
                        assert!(
                            bank.water.is_some()
                                || bank.shore && bank.height >= level
                        );
                    }
                }
            }
        }
        assert!(
            lake > 50 && river > 100,
            "missing lake or tributaries: {lake} / {river}"
        );
    }
}
