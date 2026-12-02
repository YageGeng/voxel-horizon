//! Longitudinal grades and the open or roofed cross sections that realize them.

use super::{Basin, Landform, Mark, Point, Reach, WaterBody};
use crate::hydrology::RiverCave;
use std::ops::Range;

impl Reach {
    /// Selects a continuous ridge with a daylight approach at both ends along the solved waterline.
    fn passage(&self, water: &[i32]) -> Range<usize> {
        let mut best = 0..0;
        let mut start = 0;
        let mut peak = 0;
        for (i, (ground, level)) in self.ground.iter().zip(water).enumerate() {
            let cover = ground - level;
            if cover >= 8 {
                peak = peak.max(cover);
                continue;
            }
            // Reserve the reach ends for open junctions. Narrow ribs and continuously high terrain have no two portals.
            if start >= 3
                && i + 3 < water.len()
                && i - start >= 6
                && i - start > best.len()
                && peak >= 11
            {
                best = start..i;
            }
            start = i + 1;
            peak = 0;
        }
        best
    }

    /// Solves the highest monotone profile that descends through the downstream junction with overlapping water.
    pub(super) fn profile(&self, up: i32, down: i32, tail: i32) -> Vec<i32> {
        let length = self.banks.len().saturating_sub(1) as i32;
        let mut cap = up;
        let mut water = self
            .banks
            .iter()
            .map(|&bank| {
                cap = cap.min(bank);
                cap
            })
            .collect::<Vec<_>>();
        let mut allowed = down;
        for (i, level) in water.iter_mut().enumerate().rev() {
            let t = i as i32;
            if t > 5 && t < length - tail && t % 2 == 0 {
                allowed += 1;
            }
            *level = allowed.min(*level);
            allowed = *level;
        }
        water
    }
}

/// The solved waterline and the section that can run below a ridge.
pub(super) struct RiverProfile<'a> {
    reach: &'a Reach,
    pub(super) levels: Vec<i32>,
    passage: Range<usize>,
}

impl<'a> RiverProfile<'a> {
    /// Selects a rock crossing only after fixing the downhill grade through the downstream junction.
    pub(super) fn new(reach: &'a Reach, up: i32, down: i32, tail: i32) -> Self {
        let levels = reach.profile(up, down, tail);
        let passage = reach.passage(&levels);
        Self {
            reach,
            levels,
            passage,
        }
    }

    /// Allows deep cover inside the cave, while limiting how much exposed terrain may be excavated.
    pub(super) fn fits_terrain(&self) -> bool {
        let mut deep = 0;
        for (i, (ground, level)) in
            self.reach.ground.iter().zip(&self.levels).enumerate()
        {
            if self.passage.contains(&i) {
                continue;
            }
            let cut = ground - level;
            deep += usize::from(cut > 12);
            if deep > 4 || cut > 20 {
                return false;
            }
        }
        true
    }

    /// Stamps the graded riverbed, arched roof and rock ledges under the ridge while keeping both mouths open.
    pub(super) fn carve(
        &self,
        basin: &mut Basin,
        depth: i32,
        mut raw: impl FnMut(Point) -> Landform,
    ) {
        let last = self.levels.len().saturating_sub(1) as i32;
        self.reach.shape.banks(|p, t| {
            let i = t.clamp(0, last).cast_unsigned() as usize;
            let shelf = self
                .levels
                .get(i)
                .filter(|_| self.passage.contains(&i))
                .and_then(|&level| {
                    let terrain = raw(p);
                    let ceiling = level + 5;
                    (terrain.water.is_none() && terrain.height >= ceiling + 2)
                        .then_some(RiverCave {
                            bed: (level + 1) as i16,
                            ceiling: ceiling as i16,
                        })
                });
            basin.stamp(p, shelf.map_or(Mark::Shore, Mark::Ledge));
        });
        self.reach.shape.wet(|p, t, side| {
            let station = t.clamp(0, last).cast_unsigned() as usize;
            let Some(&level) = self.levels.get(station) else {
                return;
            };
            let depth = (side + 1).min(depth).unsigned_abs() as u8;
            // An ocean inlet can cut into a river footprint even when all nearby coarse anchors were dry.
            let terrain = raw(p);
            let open = Mark::Wet(WaterBody::River, level as i16, depth);
            let mark = if let Some((WaterBody::Ocean, sea)) = terrain.water {
                Mark::Wet(WaterBody::Ocean, sea as i16, depth)
            } else if self.passage.contains(&station) {
                let relief = terrain.height - level;
                let clearance = (3 + side.min(4) + (relief / 12).clamp(0, 2))
                    .min(relief - 3);
                if clearance >= 3 {
                    Mark::Passage(
                        level as i16,
                        depth,
                        clearance.unsigned_abs() as u8,
                    )
                } else {
                    open
                }
            } else {
                open
            };
            basin.stamp(p, mark);
        });
    }
}
