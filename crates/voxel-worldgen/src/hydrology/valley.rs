//! Terrain transitions measured outward from the actual connected water footprint.
use super::Landform;
use crate::TerrainGenerator;
use voxel_chunk::Chunk;

const EDGE: usize = Chunk::SIZE as usize;
// One chunk of influence on each side, plus a sentinel for each directional sweep.
const SIDE: usize = EDGE * 3 + 2;
const REACH: u16 = (EDGE * 10) as u16;

/// Distance in tenths of a block, and the elevation of the nearest water.
#[derive(Clone, Copy)]
struct Bank {
    distance: u16,
    level: i16,
    passage_distance: u16,
}

impl Bank {
    const DISTANT: Self = Self {
        distance: REACH,
        level: i16::MIN,
        passage_distance: REACH,
    };

    /// Prefer the higher side at equal distances so another tributary cannot undercut its bank.
    fn approach(&mut self, source: Self, step: u16) {
        self.passage_distance =
            self.passage_distance.min(source.passage_distance + step);
        let distance = source.distance + step;
        if distance < self.distance
            || (distance == self.distance && source.level > self.level)
        {
            self.distance = distance;
            self.level = source.level;
        }
    }
}

/// Empty tiles allocate no bank data. The central tile stores only distances and water levels.
pub(super) struct Valley(Option<Box<[Bank; EDGE * EDGE]>>);

impl Valley {
    /// Includes wet columns across chunk and watershed divides in a bounded distance transform.
    pub(super) fn build(g: &TerrainGenerator, cx: i32, cz: i32) -> Self {
        let mut field: Option<Vec<Bank>> = None;
        for dz in -1..=1 {
            for dx in -1..=1 {
                let (tx, tz) = (cx + dx, cz + dz);
                if !(i32::MIN / Chunk::SIZE..=i32::MAX / Chunk::SIZE)
                    .contains(&tx)
                    || !(i32::MIN / Chunk::SIZE..=i32::MAX / Chunk::SIZE)
                        .contains(&tz)
                {
                    continue;
                }
                let (x, z) = (tx * Chunk::SIZE, tz * Chunk::SIZE);
                let basin = g.basin_at(x, z);
                let Some(tile) = basin.tile(x, z) else {
                    continue;
                };
                let start = (1 + (dz + 1).unsigned_abs() as usize * EDGE)
                    * SIDE
                    + 1
                    + (dx + 1).unsigned_abs() as usize * EDGE;
                for (index, level, buried) in tile.water_levels() {
                    let grid = field.get_or_insert_with(|| {
                        vec![Bank::DISTANT; SIDE * SIDE]
                    });
                    let destination =
                        start + index % EDGE + (index / EDGE) * SIDE;
                    if let Some(cell) = grid.get_mut(destination) {
                        if buried {
                            cell.passage_distance = 0;
                        } else {
                            cell.distance = 0;
                            cell.level = level;
                        }
                    }
                }
            }
        }
        let Some(mut grid) = field else {
            return Self(None);
        };
        for i in SIDE + 1..SIDE * (SIDE - 1) - 1 {
            if i % SIDE != 0 && i % SIDE != SIDE - 1 {
                Self::relax(
                    &mut grid,
                    i,
                    [
                        (i - 1, 10),
                        (i - SIDE, 10),
                        (i - SIDE - 1, 14),
                        (i - SIDE + 1, 14),
                    ],
                );
            }
        }
        for i in (SIDE + 1..SIDE * (SIDE - 1) - 1).rev() {
            if i % SIDE != 0 && i % SIDE != SIDE - 1 {
                Self::relax(
                    &mut grid,
                    i,
                    [
                        (i + 1, 10),
                        (i + SIDE, 10),
                        (i + SIDE + 1, 14),
                        (i + SIDE - 1, 14),
                    ],
                );
            }
        }
        let mut banks = Box::new([Bank::DISTANT; EDGE * EDGE]);
        let mut influenced = false;
        for (z, row) in banks.as_chunks_mut::<EDGE>().0.iter_mut().enumerate() {
            let first = (EDGE + 1 + z) * SIDE + EDGE + 1;
            let source = grid
                .get(first..first + EDGE)
                .expect("central bank row lies inside the halo");
            row.copy_from_slice(source);
            influenced |= row.iter().any(|cell| cell.distance < REACH);
        }
        Self(influenced.then_some(banks))
    }

    /// Relaxes the four already visited neighbors in one half of the eight-connected stencil.
    fn relax(grid: &mut [Bank], i: usize, neighbors: [(usize, u16); 4]) {
        let mut bank =
            *grid.get(i).expect("current bank cell is inside the sweep");
        for (neighbor, step) in neighbors {
            bank.approach(
                *grid.get(neighbor).expect("sentinel surrounds bank sweep"),
                step,
            );
        }
        if let Some(cell) = grid.get_mut(i) {
            *cell = bank;
        }
    }

    /// Cuts a shallow shore and a smooth valley shoulder, fading exactly to the original hillside.
    pub(super) fn sculpt(
        &self,
        x: i32,
        z: i32,
        land: &mut Landform,
        ocean_floor: Option<i32>,
    ) {
        if land.water.is_some() || land.cave.is_some() {
            return;
        }
        let index = ((x.cast_unsigned() & 31) | ((z.cast_unsigned() & 31) << 5))
            as usize;
        let Some(bank) = self.0.as_ref().and_then(|cells| cells.get(index))
        else {
            return;
        };
        if bank.distance >= REACH {
            return;
        }
        let level = i32::from(bank.level);
        let relief = land.height - level;
        if relief <= 0 {
            return;
        }
        let distance = f32::from(bank.distance) * 0.1;
        // High terrain needs a broader transition; flat floodplains keep most of their natural relief.
        let width = (7. + relief as f32 * 1.25).min(32.);
        if distance >= width {
            return;
        }
        let t = ((distance - 1.) / (width - 1.)).clamp(0., 1.);
        let fade = t * t * (3. - 2. * t);
        let inner = (0.24 * distance).min(relief as f32);
        // Fade excavation near a portal so the mountain around its roof keeps a supporting hillside.
        let cut = (relief as f32 - inner) * (1. - fade);
        let portal = (f32::from(bank.passage_distance) / 100.).min(1.);
        let height = land.height
            - (cut * portal * portal * (3. - 2. * portal)).round() as i32;
        // An intersecting valley must respect the waterline of an existing ocean shore.
        land.height =
            height.max(ocean_floor.unwrap_or(i32::MIN)).min(land.height);
        land.shore |= distance <= 3. && land.height <= level + 2;
    }
}
