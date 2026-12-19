//! Two nested drainage solves over world-aligned lattices. Both have bounded dependencies.
//! Each pass reads a frozen state and publishes only its mathematically valid interior.
use super::field::Geology;
use crate::WorldgenConfig;
use glam::{I64Vec2, Vec2};
use typed_builder::TypedBuilder;

pub(super) const REGION: i32 = 512;
pub(super) const STEP: i32 = 16;
const CELLS: usize = (REGION / STEP) as usize;
// The furthest competing vein center still fits five rings including
// the extra interval for the four-point stencil. Keep all passes unchanged.
const BORDER: usize = 1 + super::PROBE_REACH.div_ceil(STEP as usize);
const _: () = assert!(BORDER == 5);
const SIDE: usize = CELLS + 1 + 2 * BORDER;
/// The live area shrinks by the true dependency radius of every update.
#[derive(Clone, Copy)]
struct Passes {
    erosion: usize,
    lakes: usize,
    flow: usize,
}

impl Passes {
    /// Transport reads both a neighbor and its gradient. Drainage chooses one receiver.
    const fn halo(self) -> usize {
        2 * self.erosion + self.lakes + 1 + self.flow
    }
}

const LOCAL: Passes = Passes {
    erosion: 8,
    lakes: 6,
    flow: 20,
};
const BASIN: Passes = Passes {
    erosion: 4,
    lakes: 8,
    flow: 32,
};
const HALO: usize = LOCAL.halo();
const WIDTH: usize = SIDE + 2 * HALO;
pub(super) const BASIN_STEP: i32 = 128;
const RATIO: usize = (BASIN_STEP / STEP) as usize;
// The coarse solve covers even the outermost fine halo and its four-point stencil.
const BASIN_BORDER: usize = (BORDER + HALO).div_ceil(RATIO) + 2;
pub(super) const BASIN_SIDE: usize = CELLS / RATIO + 1 + 2 * BASIN_BORDER;
const BASIN_WIDTH: usize = BASIN_SIDE + 2 * BASIN.halo();
const _: () = assert!(REGION % BASIN_STEP == 0 && BASIN_STEP % STEP == 0);
const DIAGONAL: f32 = std::f32::consts::FRAC_1_SQRT_2;

/// The published mesh-independent samples include the destination of each river segment.
#[derive(Clone, Copy, Debug, PartialEq, TypedBuilder)]
pub(super) struct Node {
    pub altitude: f32,
    pub displacement: f32,
    pub water: f32,
    pub hardness: f32,
    pub flux: f32,
    pub direction: Vec2,
    pub drop: f32,
}

/// Boxed storage keeps a worker's stack size independent of the lattice resolution.
pub(super) struct Grid<const N: usize, const SPACING: i32> {
    first: I64Vec2,
    nodes: Box<[Node]>,
}

/// Both levels serve point queries as well as whole columns, including their shared borders.
pub(super) struct Region {
    pub(super) local: Grid<SIDE, STEP>,
    pub(super) basin: Grid<BASIN_SIDE, BASIN_STEP>,
}

#[derive(Default, Clone, Copy)]
struct Soil {
    elevation: f32,
    runoff: f32,
    sediment: f32,
}

/// A construction owns all scratch buffers. No region consults its neighbors' caches.
struct Simulation<const W: usize> {
    rock: Vec<Geology>,
    state: Vec<Soil>,
}

impl<const W: usize> Simulation<W> {
    /// Row-major traversal makes every floating-point reduction independent of request order.
    fn interior(margin: usize) -> impl Iterator<Item = usize> {
        (margin..W - margin)
            .flat_map(move |row| row * W + margin..row * W + W - margin)
    }

    /// Cardinal and diagonal grades use their respective physical travel distances.
    fn neighbors(i: usize) -> [(usize, f32); 8] {
        [
            (i - W - 1, DIAGONAL),
            (i - W, 1.),
            (i - W + 1, DIAGONAL),
            (i - 1, 1.),
            (i + 1, 1.),
            (i + W - 1, DIAGONAL),
            (i + W, 1.),
            (i + W + 1, DIAGONAL),
        ]
    }

    /// Incise soluble rock, deposit excess load and move loose talus down steep slopes.
    #[expect(
        clippy::indexing_slicing,
        reason = "The stencil discards two outer rows and columns after each transport pass."
    )]
    fn erode(&mut self, passes: Passes, spacing: f32) {
        let mut next = vec![Soil::default(); W * W];
        for step in 0..passes.erosion {
            next.fill(Soil::default());
            for i in Self::interior(2 * step + 1) {
                let soil = self.state[i];
                let rock = self.rock[i];
                let mut total = 0.;
                let mut steepest = 0.;
                let slopes = Self::neighbors(i).map(|(j, scale)| {
                    let fall = ((soil.elevation - self.state[j].elevation)
                        * scale)
                        .max(0.);
                    if fall > steepest {
                        steepest = fall;
                    }
                    let weight = fall * fall;
                    total += weight;
                    (j, weight)
                });
                // Revision 14 scales the per-step lift by k=0.6 without changing
                // the raw uplift field that geology provinces classify.
                let lift = if soil.elevation > 0. {
                    rock.uplift * 0.6
                } else {
                    0.
                };
                if total <= f32::EPSILON || soil.elevation <= 0. {
                    next[i].elevation += soil.elevation + soil.sediment + lift;
                    continue;
                }
                let runoff = soil.runoff + rock.rain;
                // Solve stream-power incision against the downhill level implicitly.
                // The dimensionless conductance scales with drainage area and inverse reach
                // length. Even a wet, steep reach cannot overshoot its receiver in one step.
                let k = runoff.sqrt()
                    * (0.26 - 0.17 * rock.hardness)
                    * (STEP as f32 / spacing).sqrt();
                let carrying = steepest * (k / (1. + k));
                let cut = (carrying - soil.sediment) * 0.72;
                next[i].elevation += soil.elevation + lift - cut;
                // Creep and slope failure move rock directly to lower neighbors rather
                // than adding it to the suspended load. Each transfer has a matching debit.
                let slope = steepest / spacing;
                // Revision 14: the failure slope is scaled by k=0.6 with all grades.
                let creep =
                    steepest * (0.012 + (slope - 0.384).clamp(0., 1.) * 0.11);
                next[i].elevation -= creep;
                // Route suspended material with the water. Evaporation leaves rock mass intact.
                for (j, weight) in slopes {
                    if weight > 0. {
                        let fraction = weight / total;
                        next[j].elevation += creep * fraction;
                        next[j].runoff += runoff * 0.82 * fraction;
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
        reason = "All water and flow arrays have W² cells. Each sweep shrinks its trusted interior by one."
    )]
    fn drain(&self, passes: Passes) -> Box<[Node]> {
        let mut level: Vec<_> =
            self.state.iter().map(|s| s.elevation.max(0.)).collect();
        let mut scratch = vec![0.; W * W];
        let margin = 2 * passes.erosion;
        for pass in 1..=passes.lakes {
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
        let margin = margin + passes.lakes + 1;
        let mut outlet = vec![0; W * W];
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
        for pass in 0..passes.flow {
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
        Self::interior(passes.halo())
            .map(|i| {
                let j = outlet[i];
                let direction = Vec2::new(
                    (j % W) as f32 - (i % W) as f32,
                    (j / W) as f32 - (i / W) as f32,
                );
                Node::builder()
                    .altitude(self.state[i].elevation)
                    .displacement(
                        self.state[i].elevation - self.rock[i].altitude,
                    )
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
        let basin = Grid::solve::<BASIN_WIDTH>(origin, BASIN, |point| {
            Geology::sample(config, point.as_dvec2())
        });
        let local = Grid::solve::<WIDTH>(origin, LOCAL, |point| {
            let mut rock = Geology::sample(config, point.as_dvec2());
            basin.shape_bedrock(config, point, &mut rock);
            rock
        });
        Self { local, basin }
    }
}

impl<const N: usize, const SPACING: i32> Grid<N, SPACING> {
    /// Publish the interior only. Every sample, including in the halo, has a world address.
    fn solve<const W: usize>(
        origin: I64Vec2,
        passes: Passes,
        sample: impl Fn(I64Vec2) -> Geology,
    ) -> Self {
        debug_assert_eq!(W, N + 2 * passes.halo());
        let spacing = i64::from(SPACING);
        let first = origin
            + I64Vec2::splat(
                (i64::from(REGION) - (N - 1) as i64 * spacing) / 2,
            );
        let low = first - I64Vec2::splat(passes.halo() as i64 * spacing);
        let rock: Vec<_> = (0..W * W)
            .map(|i| {
                let lattice = I64Vec2::new((i % W) as i64, (i / W) as i64);
                sample(low + lattice * spacing)
            })
            .collect();
        let state = rock
            .iter()
            .map(|sample| Soil {
                elevation: sample.altitude,
                ..Soil::default()
            })
            .collect();
        let mut sim = Simulation::<W> { rock, state };
        sim.erode(passes, SPACING as f32);
        Self {
            first,
            nodes: sim.drain(passes),
        }
    }

    /// A four-by-four stencil supplies slope-limited interpolation and nearby water segments.
    pub(super) fn stencil(&self, world: I64Vec2) -> ([[Node; 4]; 4], Vec2) {
        let p = world - self.first;
        let spacing = I64Vec2::splat(i64::from(SPACING));
        let cell = p.div_euclid(spacing) - I64Vec2::ONE;
        let start = usize::try_from(cell.y * N as i64 + cell.x)
            .expect("sample inside region halo");
        let samples = std::array::from_fn(|z| {
            let first = start + z * N;
            *self
                .nodes
                .get(first..first + 4)
                .and_then(|row| <&[Node; 4]>::try_from(row).ok())
                .expect("four retained nodes")
        });
        (samples, p.rem_euclid(spacing).as_vec2() / SPACING as f32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Only runoff inside the published catchment can reach a cell on a uniform slope.
    #[test]
    fn a_main_river_integrates_four_kilometres_of_upstream_weather() {
        let base = Geology::builder()
            .altitude(10.)
            .hardness(0.3)
            .rain(1.)
            .conductance(1.)
            .uplift(0.)
            .build();
        const LEN: usize = BASIN_WIDTH * BASIN_WIDTH;
        let mut sim = Simulation::<BASIN_WIDTH> {
            rock: vec![base; LEN],
            state: (0..LEN)
                .map(|i| Soil {
                    elevation: (i % BASIN_WIDTH) as f32 + 10.,
                    ..Soil::default()
                })
                .collect(),
        };
        let center = BASIN_SIDE * BASIN_SIDE / 2;
        let source = LEN / 2 + BASIN.flow;
        assert_eq!(BASIN.flow as i32 * BASIN_STEP, 4096);
        let outlet = sim.drain(BASIN)[center];
        assert_eq!(outlet.direction, Vec2::NEG_X);
        assert_eq!(outlet.flux, 33.);
        sim.rock[source].rain += 4.;
        sim.rock[source + 1].rain += 10.;
        assert_eq!(sim.drain(BASIN)[center].flux, 37.);
    }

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
                    // The new detached root search also reaches across both
                    // seams. An interior solve must produce the same clipped limbs.
                    let tile = corner + I64Vec2::new(dx, dz) * 32;
                    assert_eq!(
                        super::super::trees::Tree::grove(
                            &config, &region, tile
                        ),
                        super::super::trees::Tree::grove(
                            &config, &reference, tile
                        )
                    );
                    // Full biome queries stay within the existing root budget.
                    // At the outer mineral limit only the center ground is sampled.
                    let reach = super::super::PROBE_REACH as i64;
                    for a in (-5..=5).chain([-54, 54, -reach, reach]) {
                        for b in 0..=240 {
                            for delta in [
                                I64Vec2::new(a, b * (2 * dz + 1)),
                                I64Vec2::new(b * (2 * dx + 1), a),
                            ] {
                                let p = corner + delta;
                                assert_eq!(
                                    region.local.stencil(p),
                                    reference.local.stencil(p),
                                    "different runoff on seam {p:?}"
                                );
                                assert_eq!(
                                    region.basin.stencil(p),
                                    reference.basin.stencil(p),
                                    "different basin at {p:?}"
                                );
                                if a.abs() == reach {
                                    assert_eq!(
                                        region.sample(&config, p).0,
                                        reference.sample(&config, p).0,
                                        "different vein datum at {p:?}"
                                    );
                                } else {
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
        const LEN: usize = WIDTH * WIDTH;
        let mut sim = Simulation::<WIDTH> {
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
        sim.erode(LOCAL, STEP as f32);
        assert!(sim.state[center].elevation < 80.);
        assert!(sim.state[center + 1].elevation > 10.);
        let mass: f64 = Simulation::<WIDTH>::interior(HALO)
            .map(|i| f64::from(sim.state[i].elevation) - 10.)
            .sum();
        assert!((mass - 80.).abs() < 0.001, "mass delta {}", mass - 80.);
    }
}
