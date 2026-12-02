//! Bounded ocean masks derived from jittered continental samples.
use glam::{I64Vec2, Vec2};

use super::{Landform, WORLD_BOTTOM, WORLD_TOP, WaterBody};
use crate::{TerrainGenerator, hash::ColumnHash};

const GRID: i32 = 1024;
const MAX_RADIUS: i32 = 512 + 64;
const COAST: i32 = 16;
/// A basin has a solid core and a continuous, world-space coastline.
struct Bowl {
    center: I64Vec2,
    radius: f32,
    rotation: Vec2,
}

impl Bowl {
    /// Returns signed distance along a radius, positive inside the shore.
    fn depth(&self, point: I64Vec2) -> f32 {
        let delta = (point - self.center).as_vec2();
        if delta.abs().max_element() > MAX_RADIUS as f32 {
            return f32::NEG_INFINITY;
        }
        let length = delta.length();
        let dir = delta / length.max(1.);
        let x = self.rotation.dot(dir);
        let y = self.rotation.perp_dot(dir);
        // The two bounded harmonics displace the rim by at most 48 blocks, leaving 16 for the dry apron.
        self.radius + 28. * (2. * x * y) + 20. * x * (x * x - 3. * y * y)
            - length
    }
}

/// All potential basins reaching a particular 1024-block square.
pub(super) struct OceanMap(Vec<Bowl>);

impl OceanMap {
    /// Addresses an ocean query without rounding negative coordinates toward the origin.
    pub(super) fn key(x: i32, z: i32) -> (i32, i32) {
        (x.div_euclid(GRID), z.div_euclid(GRID))
    }

    /// The largest offset plus radius fits inside one neighboring cell on either side.
    pub(super) fn build(g: &TerrainGenerator, (cx, cz): (i32, i32)) -> Self {
        let mut bowls = Vec::with_capacity(9);
        for z in cz - 1..=cz + 1 {
            for x in cx - 1..=cx + 1 {
                let hash = ColumnHash::new(g.config.seed, x, z, 0x7365_6173).0;
                let center = I64Vec2::new(i64::from(x), i64::from(z))
                    * i64::from(GRID)
                    + I64Vec2::new(
                        256 + (hash % 513) as i64,
                        256 + ((hash >> 12) % 513) as i64,
                    );
                let bounded = center.clamp(
                    I64Vec2::splat(i64::from(i32::MIN)),
                    I64Vec2::splat(i64::from(i32::MAX)),
                );
                if g.noise.continent(bounded.x as f32, bounded.y as f32) > 0.05
                {
                    continue;
                }
                let angle =
                    ((hash >> 48) as f32) * (std::f32::consts::TAU / 65536.);
                bowls.push(Bowl {
                    center,
                    radius: 192. + ((hash >> 24) % 321) as f32,
                    rotation: Vec2::from_angle(angle),
                });
            }
        }
        Self(bowls)
    }

    /// Carves the sea floor and a dry coastal apron inside the same finite influence radius.
    pub(super) fn sculpt(
        &self,
        point: I64Vec2,
        base: i32,
        level: i32,
    ) -> Landform {
        let depth = self
            .0
            .iter()
            .map(|b| b.depth(point))
            .fold(f32::NEG_INFINITY, f32::max);
        if depth <= -(COAST as f32) {
            return Landform::dry(base);
        }
        // Reserve the outermost 16 blocks of the mask for a gradual rise to the original relief.
        if depth <= 0. {
            let t = 1. + depth / COAST as f32;
            let height =
                ((1. - t) * base as f32 + t * level as f32).round() as i32;
            return Landform::builder()
                .height(
                    (if t > 0.8 { height.max(level) } else { height })
                        .clamp(WORLD_BOTTOM, WORLD_TOP),
                )
                .shore(t > 0.8)
                .build();
        }
        let submerged = depth;
        let bed = level
            .saturating_sub((submerged * 0.24).ceil().clamp(1., 56.) as i32)
            .clamp(WORLD_BOTTOM, WORLD_TOP);
        Landform::builder()
            .height(bed)
            .water((bed < level).then_some((WaterBody::Ocean, level)))
            .build()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The worst possible jitter, maximum basin and apron cannot reach beyond the nine-cell lookup.
    #[test]
    fn finite_mask_matches_an_expanded_reference_at_borders() {
        for (x, z) in [
            (0_i32, -1_i32),
            (-1024, 1024),
            (i32::MIN, i32::MAX),
            (i32::MAX, i32::MIN),
        ] {
            let (cx, cz) = OceanMap::key(x, z);
            let point = I64Vec2::new(x.into(), z.into());
            for shift in [256_i64, 768] {
                let map = |span: i32| {
                    let mut bowls = Vec::new();
                    for i in cx - span..=cx + span {
                        for j in cz - span..=cz + span {
                            bowls.push(Bowl {
                                center: I64Vec2::new(i.into(), j.into()) * 1024
                                    + I64Vec2::splat(shift),
                                radius: 512.,
                                rotation: Vec2::X,
                            });
                        }
                    }
                    OceanMap(bowls).sculpt(point, 23, 48)
                };
                assert_eq!(map(1_i32), map(2_i32));
            }
        }
    }
}
