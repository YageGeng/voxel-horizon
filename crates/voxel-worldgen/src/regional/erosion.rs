//! A finite-dependency erosion solve over a world-aligned lattice.
//! Each pass reads a frozen state and publishes only its mathematically valid interior.
use super::field::Geology;
use crate::WorldgenConfig;
use glam::{I64Vec2, Vec2};
use typed_builder::TypedBuilder;

pub(super) const REGION: i32 = 512;
pub(super) const STEP: i32 = 16;
const CELLS: usize = (REGION / STEP) as usize;
// One extra interpolation interval on both sides includes tree roots outside the tile.
const BORDER: usize = 2;
const SIDE: usize = CELLS + 1 + 2 * BORDER;
const EROSION_STEPS: usize = 8;
const LAKE_STEPS: usize = 6;
// A catchment extends up to 320 blocks upstream, independently of map extent.
const FLOW_STEPS: usize = 20;
// A receiver reads sources one cell away. Each source reads its own neighbors.
// Filling depressions, choosing receivers and routing runoff each cost one cell per step.
const HALO: usize = 2 * EROSION_STEPS + LAKE_STEPS + 1 + FLOW_STEPS;
const WIDTH: usize = SIDE + 2 * HALO;
const LEN: usize = WIDTH * WIDTH;
const DIAGONAL: f32 = std::f32::consts::FRAC_1_SQRT_2;

/// The published mesh-independent samples include the destination of each river segment.
#[derive(Clone, Copy, Debug, PartialEq, TypedBuilder)]
pub(super) struct Node {
    pub altitude: f32,
    pub water: f32,
    pub hardness: f32,
    pub flux: f32,
    pub direction: Vec2,
    pub drop: f32,
}

/// Boxed storage keeps a worker's stack size independent of the lattice resolution.
pub(super) struct Region {
    origin: I64Vec2,
    nodes: Box<[Node]>,
}

#[derive(Default, Clone, Copy)]
struct Soil {
    elevation: f32,
    runoff: f32,
    sediment: f32,
}

/// A construction owns all scratch buffers. No region consults its neighbors' caches.
struct Simulation {
    rock: Vec<Geology>,
    state: Vec<Soil>,
}

impl Simulation {
    /// Row-major traversal makes every floating-point reduction independent of request order.
    fn interior(margin: usize) -> impl Iterator<Item = usize> {
        (margin..WIDTH - margin).flat_map(move |row| {
            row * WIDTH + margin..row * WIDTH + WIDTH - margin
        })
    }

    /// Cardinal and diagonal grades use their respective physical travel distances.
    fn neighbors(i: usize) -> [(usize, f32); 8] {
        [
            (i - WIDTH - 1, DIAGONAL),
            (i - WIDTH, 1.),
            (i - WIDTH + 1, DIAGONAL),
            (i - 1, 1.),
            (i + 1, 1.),
            (i + WIDTH - 1, DIAGONAL),
            (i + WIDTH, 1.),
            (i + WIDTH + 1, DIAGONAL),
        ]
    }

    /// Incise soluble rock, deposit excess load and move loose talus down steep slopes.
    #[expect(
        clippy::indexing_slicing,
        reason = "The stencil discards two outer rows and columns after each transport pass."
    )]
    fn erode(&mut self) {
        let mut next = vec![Soil::default(); LEN];
        for step in 0..EROSION_STEPS {
            next.fill(Soil::default());
            for i in Self::interior(2 * step + 1) {
                let soil = self.state[i];
                let rock = self.rock[i];
                let mut total = 0.;
                let mut steepest = 0.;
                let mut sink = i;
                let slopes = Self::neighbors(i).map(|(j, scale)| {
                    let fall = ((soil.elevation - self.state[j].elevation)
                        * scale)
                        .max(0.);
                    if fall > steepest {
                        steepest = fall;
                        sink = j;
                    }
                    let weight = fall * fall;
                    total += weight;
                    (j, weight)
                });
                let lift = if soil.elevation > 0. { rock.uplift } else { 0. };
                if total <= f32::EPSILON || soil.elevation <= 0. {
                    next[i].elevation += soil.elevation + soil.sediment + lift;
                    continue;
                }
                let runoff = soil.runoff + rock.rain;
                let capacity =
                    runoff.sqrt() * steepest * (0.32 - 0.19 * rock.hardness);
                let cut =
                    ((capacity - soil.sediment) * 0.6).min(steepest * 0.32);
                let talus = (steepest - STEP as f32 * 0.78).max(0.) * 0.12;
                next[i].elevation += soil.elevation + lift - cut - talus;
                next[sink].elevation += talus;
                // Route suspended material with the water. Evaporation leaves rock mass intact.
                for (j, weight) in slopes {
                    if weight > 0. {
                        let fraction = weight / total;
                        next[j].runoff += runoff * 0.76 * fraction;
                        next[j].sediment += (soil.sediment + cut) * fraction;
                    }
                }
            }
            std::mem::swap(&mut self.state, &mut next);
        }
        for cell in &mut self.state {
            cell.elevation += cell.sediment;
        }
    }

    /// Raise local sinks toward their lowest spill, then trace a bounded upstream catchment.
    #[expect(
        clippy::indexing_slicing,
        reason = "All water and flow arrays have LEN cells. Each sweep shrinks its trusted interior by one."
    )]
    fn drain(&self) -> Box<[Node]> {
        let mut level: Vec<_> =
            self.state.iter().map(|s| s.elevation.max(0.)).collect();
        let mut scratch = vec![0.; LEN];
        let margin = 2 * EROSION_STEPS;
        for pass in 1..=LAKE_STEPS {
            for i in Self::interior(margin + pass) {
                let spill = Self::neighbors(i)
                    .into_iter()
                    .map(|(j, _)| level[j])
                    .fold(f32::INFINITY, f32::min);
                // A sub-voxel gradient routes inflow through level lakes without cycles.
                scratch[i] = if self.state[i].elevation <= 0. {
                    0.
                } else {
                    self.state[i].elevation.max(spill + 0.01)
                };
            }
            std::mem::swap(&mut scratch, &mut level);
        }
        let margin = margin + LAKE_STEPS + 1;
        let mut outlet = vec![0; LEN];
        for i in Self::interior(margin) {
            let mut grade = 0.;
            outlet[i] = i;
            for (j, scale) in Self::neighbors(i) {
                // Prefer permeable receivers when the downhill grades are similar.
                let slope =
                    (level[i] - level[j]) * scale * self.rock[j].conductance;
                if slope > grade {
                    outlet[i] = j;
                    grade = slope;
                }
            }
        }
        let mut flux: Vec<_> = self.rock.iter().map(|r| r.rain).collect();
        for pass in 0..FLOW_STEPS {
            for (value, rock) in scratch.iter_mut().zip(&self.rock) {
                *value = rock.rain;
            }
            for i in Self::interior(margin + pass) {
                let j = outlet[i];
                if i != j {
                    scratch[j] += flux[i];
                }
            }
            std::mem::swap(&mut scratch, &mut flux);
        }
        Self::interior(HALO)
            .map(|i| {
                let j = outlet[i];
                let direction = Vec2::new(
                    (j % WIDTH) as f32 - (i % WIDTH) as f32,
                    (j / WIDTH) as f32 - (i / WIDTH) as f32,
                );
                Node::builder()
                    .altitude(self.state[i].elevation)
                    .water(level[i])
                    .hardness(self.rock[i].hardness)
                    .flux(flux[i])
                    .direction(direction)
                    .drop(level[i] - level[j])
                    .build()
            })
            .collect()
    }
}

impl Region {
    /// Negative coordinates use Euclidean ownership, so a zero crossing has no special case.
    pub(super) fn key(x: i32, z: i32) -> (i32, i32) {
        (x.div_euclid(REGION), z.div_euclid(REGION))
    }

    /// Sample a finite halo in i64, including the outermost representable block coordinates.
    pub(super) fn build(config: &WorldgenConfig, key: (i32, i32)) -> Self {
        let origin =
            I64Vec2::new(key.0.into(), key.1.into()) * i64::from(REGION);
        Self::simulate(config, origin)
    }

    /// The valid interior depends only on its world origin, not on the partition layout.
    fn simulate(config: &WorldgenConfig, origin: I64Vec2) -> Self {
        let low =
            origin - I64Vec2::splat((BORDER + HALO) as i64 * i64::from(STEP));
        let rock: Vec<_> = (0..LEN)
            .map(|i| {
                let lattice =
                    I64Vec2::new((i % WIDTH) as i64, (i / WIDTH) as i64);
                Geology::sample(
                    config,
                    (low + lattice * i64::from(STEP)).as_dvec2(),
                )
            })
            .collect();
        let state = rock
            .iter()
            .map(|sample| Soil {
                elevation: sample.altitude,
                ..Soil::default()
            })
            .collect();
        let mut sim = Simulation { rock, state };
        sim.erode();
        Self {
            origin,
            nodes: sim.drain(),
        }
    }

    /// A four-by-four stencil supplies slope-limited interpolation and nearby water segments.
    pub(super) fn stencil(&self, world: I64Vec2) -> ([[Node; 4]; 4], Vec2) {
        let p = world - self.origin;
        let spacing = I64Vec2::splat(i64::from(STEP));
        let cell = p.div_euclid(spacing) + I64Vec2::splat(BORDER as i64 - 1);
        let start = usize::try_from(cell.y * SIDE as i64 + cell.x)
            .expect("sample inside region halo");
        let samples = std::array::from_fn(|z| {
            let first = start + z * SIDE;
            *self
                .nodes
                .get(first..first + 4)
                .and_then(|row| <&[Node; 4]>::try_from(row).ok())
                .expect("four retained nodes")
        });
        (samples, p.rem_euclid(spacing).as_vec2() / STEP as f32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Re-solve a shared seam in the middle of an offset grid, far from its artificial edges.
    #[test]
    fn shared_edges_and_corners_match_an_interior_solve() {
        let mut config: WorldgenConfig = serde_json::from_str(include_str!(
            "../../../../assets/content/data/horizon/worldgen/settings.json"
        ))
        .unwrap();
        for (seed, x, z) in [
            (20261128, 0, 0),
            (-1980697397, -512, 16384),
            (i32::MAX, 1_998_004_224, -1_900_000_256),
        ] {
            config.seed = seed;
            let corner = I64Vec2::new(x, z);
            let reference =
                Region::simulate(&config, corner - I64Vec2::splat(256));
            for dx in [-1, 0] {
                for dz in [-1, 0] {
                    let origin =
                        corner + I64Vec2::new(dx, dz) * i64::from(REGION);
                    let region = Region::simulate(&config, origin);
                    for a in -5..=5 {
                        for b in 0..=240 {
                            for delta in [
                                I64Vec2::new(a, b * (2 * dz + 1)),
                                I64Vec2::new(b * (2 * dx + 1), a),
                            ] {
                                let p = corner + delta;
                                assert_eq!(
                                    region.stencil(p),
                                    reference.stencil(p),
                                    "different runoff on seam {p:?}"
                                );
                                assert_eq!(
                                    region.surface(&config, p),
                                    reference.surface(&config, p),
                                    "different block at {p:?}"
                                );
                            }
                        }
                    }
                }
            }
        }
    }

    /// Transport must remove soil from a peak and deposit it lower down without creating mass.
    #[test]
    fn a_closed_hill_erodes_and_conserves_sediment() {
        let base = Geology::builder()
            .altitude(10.)
            .hardness(0.3)
            .rain(1.)
            .conductance(1.)
            .uplift(0.)
            .build();
        let mut sim = Simulation {
            rock: vec![base; LEN],
            state: vec![
                Soil {
                    elevation: 10.,
                    ..Soil::default()
                };
                LEN
            ],
        };
        let center = LEN / 2;
        sim.state[center].elevation = 90.;
        sim.erode();
        assert!(sim.state[center].elevation < 80.);
        assert!(sim.state[center + 1].elevation > 10.);
        let mass: f64 = Simulation::interior(HALO)
            .map(|i| f64::from(sim.state[i].elevation) - 10.)
            .sum();
        assert!((mass - 80.).abs() < 0.001, "mass delta {}", mass - 80.);
    }
}
