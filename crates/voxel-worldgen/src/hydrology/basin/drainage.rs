//! Resolves hydraulic connectivity on the final voxel footprint, after tributaries have merged.

use super::{Basin, Mark, Point, WaterBody};
use std::collections::{HashMap, VecDeque};

/// Columns draining to a terminal and ledges that open into those connected passages.
#[derive(Default)]
struct Draining(HashMap<Point, [u32; 32]>);

impl Draining {
    /// Marks each column once; all levels on a shared plateau are reached by the same traversal.
    fn visit(&mut self, tile: Point, index: usize) -> bool {
        let rows = self.0.entry(tile).or_default();
        let row = rows
            .get_mut(index / 32)
            .expect("a local column fits in the tile");
        let bit = 1 << (index % 32);
        let fresh = *row & bit == 0;
        *row |= bit;
        fresh
    }
}

impl Basin {
    /// Follows non-rising river grades backwards from their outlets, repairing shallow step edges.
    pub(super) fn connect_outlets(&mut self) {
        let mut queue = VecDeque::new();
        for (&(cx, cz), tile) in &self.tiles {
            for (i, mark) in tile.0.iter().enumerate() {
                if let Mark::Wet(WaterBody::Lake | WaterBody::Ocean, level, _) =
                    *mark
                {
                    queue.push_back((
                        cx * 32 + (i % 32) as i32,
                        cz * 32 + (i / 32) as i32,
                        level,
                        0_u8,
                    ));
                }
            }
        }
        let mut draining = Draining::default();
        while let Some((x, z, down, clearance)) = queue.pop_front() {
            for (dx, dz) in [(0, -1), (-1, 0), (1, 0), (0, 1)] {
                let (Some(x), Some(z)) = (x.checked_add(dx), z.checked_add(dz))
                else {
                    continue;
                };
                let key = (x.div_euclid(32), z.div_euclid(32));
                let Some(tile) = self.tiles.get_mut(&key) else {
                    continue;
                };
                let i = (z.rem_euclid(32) * 32 + x.rem_euclid(32))
                    .cast_unsigned() as usize;
                let (up, depth, headroom) = match tile.0.get_mut(i) {
                    Some(Mark::Wet(WaterBody::River, up, depth)) => {
                        (*up, depth, 0)
                    },
                    Some(Mark::Passage(up, depth, height)) => {
                        (*up, depth, *height)
                    },
                    Some(Mark::Ledge(ledge)) => {
                        // A shelf must share at least one dry cell face with a surviving passage.
                        let lowest = ledge.bed.max(down) + 1;
                        let highest = (ledge.ceiling - 1)
                            .min(down + i16::from(clearance));
                        if clearance > 0 && lowest <= highest {
                            draining.visit(key, i);
                        }
                        continue;
                    },
                    _ => continue,
                };
                if !(down..=down + 1).contains(&up) {
                    continue;
                }
                // At a one-block fall both water surfaces need a common vertical face. Deepen only the upper water column.
                *depth = (*depth).max(1 + u8::from(up > down));
                if draining.visit(key, i) {
                    queue.push_back((x, z, up, headroom));
                }
            }
        }
        // A curve overlap can leave an isolated pocket. Keep the original terrain there.
        for (key, tile) in &mut self.tiles {
            let rows = draining.0.get(key);
            for (i, mark) in tile.0.iter_mut().enumerate() {
                if matches!(
                    mark,
                    Mark::Wet(WaterBody::River, ..)
                        | Mark::Passage(..)
                        | Mark::Ledge(_)
                ) && rows
                    .and_then(|r| r.get(i / 32))
                    .is_none_or(|row| row & (1 << (i % 32)) == 0)
                {
                    *mark = Mark::Natural;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hydrology::Landform;

    /// A low dead end cannot drain over a higher sill, while each shallow descending step stays connected.
    #[test]
    fn shallow_steps_connect_but_an_uphill_pocket_is_discarded() {
        let mut basin = Basin::default();
        basin.stamp((0, 0), Mark::Wet(WaterBody::Lake, 48, 3));
        for (x, level) in [(1, 49), (2, 50), (3, 49)] {
            basin.stamp((x, 0), Mark::Wet(WaterBody::River, level, 1));
        }
        basin.connect_outlets();
        for (x, level) in [(1, 49), (2, 50)] {
            let mut ground = Landform::dry(70);
            basin.apply(x, 0, &mut ground);
            assert_eq!(ground.water, Some((WaterBody::River, level)));
            assert_eq!(ground.height, level - 2);
        }
        let mut pocket = Landform::dry(70);
        basin.apply(3, 0, &mut pocket);
        assert_eq!(pocket, Landform::dry(70));
    }

    /// Only ledges opening into a surviving underground channel are carved, including over a tile seam.
    #[test]
    fn ledges_follow_the_final_connected_passages() {
        use crate::hydrology::RiverCave;

        let mut basin = Basin::default();
        let ledge = RiverCave {
            bed: 50,
            ceiling: 54,
        };
        for (x, mark) in [
            (30, Mark::Wet(WaterBody::Lake, 48, 3)),
            (31, Mark::Passage(49, 2, 3)),
            (32, Mark::Wet(WaterBody::River, 50, 2)),
            (33, Mark::Passage(49, 2, 3)),
            (34, Mark::Ledge(ledge)),
        ] {
            basin.stamp((x, 31), mark);
        }
        basin.stamp((31, 32), Mark::Ledge(ledge));
        basin.stamp(
            (31, 30),
            Mark::Ledge(RiverCave {
                bed: 54,
                ceiling: 58,
            }),
        );
        basin.connect_outlets();
        for (p, cave) in [
            ((31, 32), Some(ledge)),
            ((33, 31), None),
            ((34, 31), None),
            ((31, 30), None),
        ] {
            let mut land = Landform::dry(70);
            basin.apply(p.0, p.1, &mut land);
            assert_eq!(land.cave, cave, "unexpected cave at {p:?}");
        }
    }
}
