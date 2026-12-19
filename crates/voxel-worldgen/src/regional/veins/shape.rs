//! Geometry and density sampling in local block-center coordinates.
use super::{Origin, Vein};
use crate::{
    OreWindow, ShapeKind,
    regional::field::{hash, noise, unit},
};
use glam::{I64Vec2, Vec2, Vec3};
use std::{f32::consts::FRAC_1_SQRT_2, ops::RangeInclusive};
use voxel_chunk::{Chunk, ChunkPos};

/// Draw geometry once per body, leaving only position-dependent work to the slice.
#[derive(Clone, Copy)]
pub(super) enum Shape {
    Cluster { half: i32, lobes: [Vec3; 3] },
    Disc { thickness: i32, channel: u64 },
    Pipe { half: i32, axis: Vec2, channel: u64 },
}

impl Origin<'_> {
    /// Channels 4 through 12 describe the lobes, ragged disc edge or inclined pipe axis.
    pub(super) fn shape(self, window: &OreWindow) -> Shape {
        match window.shape {
            ShapeKind::Cluster => Shape::Cluster {
                half: window.half_height.expect("cluster half-height"),
                lobes: [4, 7, 10].map(|first| {
                    Vec3::from_array(
                        [first, first + 1, first + 2]
                            .map(|k| unit(self.hash(k)) - 0.5),
                    )
                }),
            },
            ShapeKind::Disc => Shape::Disc {
                thickness: window.thickness.expect("disc thickness"),
                channel: self.hash(4),
            },
            ShapeKind::Pipe => {
                // Use exact cardinal axes and the same rounded diagonals on every host.
                let d = FRAC_1_SQRT_2;
                let axis = match self.hash(4) % 8 {
                    0 => Vec2::X,
                    1 => Vec2::new(d, d),
                    2 => Vec2::Y,
                    3 => Vec2::new(-d, d),
                    4 => Vec2::NEG_X,
                    5 => Vec2::new(-d, -d),
                    6 => Vec2::NEG_Y,
                    _ => Vec2::new(d, -d),
                };
                Shape::Pipe {
                    half: window.half_height.expect("pipe half-height"),
                    axis,
                    channel: self.hash(5),
                }
            },
        }
    }
}

impl Vein {
    /// Return the inclusive horizontal box in wide coordinates, including the full pipe drift.
    pub(in crate::regional) fn bounds(&self) -> (I64Vec2, I64Vec2) {
        let pad = I64Vec2::splat(self.reach);
        (self.center - pad, self.center + pad)
    }

    /// Intersect the conservative body, absolute depth window and world before any bit shift.
    pub(super) fn heights(&self) -> RangeInclusive<i32> {
        let half = match self.shape {
            Shape::Cluster { half, .. } | Shape::Pipe { half, .. } => half,
            Shape::Disc { thickness, .. } => 2 + thickness / 2,
        };
        let lo = (self.y - half)
            .max(*self.window.start())
            .max(ChunkPos::MIN_Y * Chunk::SIZE);
        let hi = (self.y + half)
            .min(*self.window.end())
            .min(ChunkPos::MAX_Y * Chunk::SIZE - 1);
        lo..=hi
    }

    /// Derive thickness and density from the same rough edge and the gently warped plane.
    fn disc(
        &self,
        p: I64Vec2,
        smooth: i32,
        thickness: i32,
        channel: u64,
    ) -> Option<(RangeInclusive<i32>, f64)> {
        // The noisy radius never exceeds size. Skip the corners of the
        // bounding square before sampling noise, keeping the exact rim.
        let distance = (p - self.center).as_vec2().length();
        if distance > self.size as f32 {
            return None;
        }
        let n = noise(self.seed, p.as_dvec2() / 12., channel).clamp(-1., 1.);
        let radius = self.size as f32 * (0.9 + 0.1 * n);
        let rho = distance / radius;
        if rho > 1. {
            return None;
        }
        let plane = self.y + smooth.saturating_sub(self.smooth).clamp(-2, 2);
        let t = ((thickness as f32 * ((1. - rho) / 0.25).clamp(0., 1.)).ceil()
            as i32)
            .max(1);
        let top = plane + (t - 1) / 2;
        Some((top + 1 - t..=top, 1. - 0.4 * f64::from(rho).powi(2)))
    }

    /// With no height, project every lobe onto the horizontal plane. Each
    /// contribution then bounds its value at any Y in this column from above.
    #[inline]
    fn cluster(&self, d: Vec2, height: Option<f32>, lobes: [Vec3; 3]) -> bool {
        let size = self.size as f32;
        let v = Vec3::new(d.x / size, height.unwrap_or(0.), d.y / size);
        let mut field = (1. - v.length_squared() / 0.64).max(0.);
        for mut lobe in lobes {
            if height.is_none() {
                lobe.y = 0.;
            }
            field += (1. - v.distance_squared(lobe) / 0.25).max(0.);
        }
        field >= 0.40
    }

    /// Bound the column's Y scan without excluding any voxel the point query can accept.
    pub(in crate::regional) fn span(
        &self,
        p: I64Vec2,
        smooth: i32,
    ) -> Option<RangeInclusive<i32>> {
        let delta = p - self.center;
        if delta.abs().max_element() > self.reach {
            return None;
        }
        let mut range = self.heights();
        match self.shape {
            Shape::Disc { thickness, channel } => {
                let (local, _) = self.disc(p, smooth, thickness, channel)?;
                range = (*range.start()).max(*local.start())
                    ..=(*range.end()).min(*local.end());
            },
            // Reject the entire height scan only when even the projected field misses.
            Shape::Cluster { lobes, .. }
                if !self.cluster(delta.as_vec2(), None, lobes) =>
            {
                return None;
            },
            _ => {},
        }
        (!range.is_empty()).then_some(range)
    }

    /// Test the contour and then the independent density draw at one absolute world cell.
    pub(in crate::regional) fn hits(
        &self,
        p: I64Vec2,
        y: i32,
        smooth: i32,
    ) -> bool {
        // Subtract in i64 first so adjacent blocks remain distinct near both world edges.
        let delta = p - self.center;
        if delta.abs().max_element() > self.reach {
            return false;
        }
        let d = delta.as_vec2();
        let dy = y - self.y;
        let size = self.size as f32;
        let edge = match self.shape {
            Shape::Cluster { half, lobes } => {
                // Use the same arithmetic as the projection with the real normalized Y.
                if dy.abs() > half
                    || !self.cluster(d, Some(dy as f32 / half as f32), lobes)
                {
                    return false;
                }
                1.
            },
            Shape::Disc { thickness, channel } => {
                let Some((span, edge)) =
                    self.disc(p, smooth, thickness, channel)
                else {
                    return false;
                };
                if !span.contains(&y) {
                    return false;
                }
                edge
            },
            Shape::Pipe {
                half,
                axis,
                channel,
            } => {
                if dy.abs() > half {
                    return false;
                }
                let t = dy as f32 / half as f32;
                let n =
                    noise(self.seed, p.as_dvec2() / 8., channel).clamp(-1., 1.);
                let radius = size
                    * (1. - 0.35 * t * t - 0.10 * t + 0.08 * n).clamp(0.4, 1.);
                if (d - axis * (6. * t)).length_squared() > radius * radius {
                    return false;
                }
                1.
            },
        };
        let channel =
            self.density_channel ^ (u64::from(y.cast_unsigned()) << 32);
        f64::from(unit(hash(self.seed, p, channel))) < self.density * edge
    }
}

#[cfg(test)]
mod tests {
    use super::super::*;
    use crate::WindowKey;
    use std::path::Path;
    use voxel_assets::ContentRules;

    /// Hold the center fixed to separate shape, density and priority from origin sampling.
    #[test]
    fn veins_shapes_and_priority() {
        let rules = ContentRules::load_dir(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/content"),
        )
        .unwrap();
        let mut config: WorldgenConfig =
            serde_json::from_str(&rules.worldgen.0).unwrap();
        // Hold the flat surface at Y=274 so depth 174 still centers every body on Y=100.
        config.height_spline =
            vec![[0., (274 - config.sea_level.unwrap()) as f32]];
        config.detail_frequency = 0.;
        config.mountain_frequency = 0.;
        config.cave_threshold = 0.;
        let ids =
            Palette::try_from((&config, rules.blocks.0.as_ref())).unwrap();
        let region = Region::build(&config, (-1, -1));
        let mut replay = Replay::from((&config, &region, &ids));
        let p = I64Vec2::new(-19, -3);
        let make = |salt, key| {
            let (i, ore) = config
                .ores
                .iter()
                .enumerate()
                .find(|(_, o)| o.salt == salt)
                .unwrap();
            let origin = Origin {
                seed: config.seed,
                q: I64Vec2::new(-2, -1),
                ore,
            };
            let window = ore.windows.iter().find(|w| w.key == key).unwrap();
            let draw = Draw {
                window,
                center: p,
                depth: 174,
            };
            let mut vein = replay.place(origin, ids.ores[i], draw).unwrap();
            // Sample the geometry in isolation, even for shallow discs forced down to Y=100.
            vein.window = ChunkPos::MIN_Y * Chunk::SIZE
                ..=ChunkPos::MAX_Y * Chunk::SIZE - 1;
            vein.density = 1.;
            vein
        };
        let disc_spans = [1311, 1312].map(|salt| {
            let vein = make(salt, WindowKey::Normal);
            vein.span(p, vein.smooth).unwrap()
        });
        assert_eq!(disc_spans, [99..=100, 99..=101]);
        let mut disc = make(1312, WindowKey::Normal);
        assert_eq!(disc.span(p, disc.smooth + 20), Some(101..=103));
        assert_eq!(disc.span(p, disc.smooth - 20), Some(97..=99));
        // Noise vanishes at the origin. Nine cells is exactly rho=1 for size ten.
        disc.center = I64Vec2::new(-9, 0);
        disc.size = 10;
        disc.reach = 10;
        assert_eq!(disc.span(I64Vec2::ZERO, disc.smooth), Some(100..=100));
        assert_eq!(disc.span(I64Vec2::X, disc.smooth), None);
        // This point's density roll is 11353907 / 2^24, above the rim's 0.6.
        assert!(!disc.hits(I64Vec2::ZERO, 100, disc.smooth));
        disc.center = I64Vec2::ZERO;
        assert!(disc.hits(I64Vec2::ZERO, 100, disc.smooth));
        let pipe = make(1321, WindowKey::Normal);
        assert_eq!(
            pipe.bounds(),
            (p - I64Vec2::splat(10), p + I64Vec2::splat(10))
        );
        // H(4)%8 = 6, so the upper end of this pipe points due north.
        let mut thin = pipe.clone();
        thin.size = 1;
        thin.reach = 7;
        for sign in [-1, 1] {
            let end = p - I64Vec2::Y * (6 * i64::from(sign));
            // The shipped pipe window has a 42-block half-height (TERRAIN_REVISION 14).
            let y = 100 + 42 * sign;
            assert!(pipe.hits(end, y, 0));
            assert!(!pipe.hits(end, y + sign, 0));
            assert!(!pipe.hits(p, y, 0));
            assert!(!pipe.hits(end + 4 * I64Vec2::X, y, 0));
            // At unit radius, both tips have a sub-block radius. Either a five-
            // or seven-block shift would miss the one expected axial voxel.
            assert!(thin.hits(end, y, 0));
            assert!(!thin.hits(end + I64Vec2::Y, y, 0));
            assert!(!thin.hits(end - I64Vec2::Y, y, 0));
        }
        let a = make(1304, WindowKey::Deep);
        let b = make(1305, WindowKey::Deep);
        assert!(a.hits(p, 100, 0) && b.hits(p, 100, 0));
        // A negative Y uses the unsigned low 32 bits as the upper channel word.
        // Equality must fail even for a center voxel at full geometric strength.
        let mut boundary = a.clone();
        boundary.y = -1;
        boundary.density = 939074. / 16777216.;
        assert!(!boundary.hits(p, -1, 0));
        boundary.density = boundary.density.next_up();
        assert!(boundary.hits(p, -1, 0));
        let column = replay.column_with(p, region.surface(&config, p));
        let origin = I64Vec2::splat(-32);
        let index = 13 + 29 * 32;
        let ordered =
            VeinIndex::new(origin, vec![b.clone(), a.clone(), a.clone()]);
        assert_eq!(ordered.at(index).count(), 2);
        let (winning_key, state) =
            column.winner(p, 100, ordered.at(index)).unwrap();
        assert_eq!(winning_key, (1304, -1, -2, WindowKey::Deep));
        assert_eq!(
            rules.blocks.0.state_name(state),
            "horizon:ore_bismuthinite[host=granite]"
        );
        let mut high = pipe;
        let ordered = VeinIndex::new(origin, vec![a.clone(), high.clone()]);
        assert_eq!(
            column.winner(p, 100, ordered.at(index)).unwrap().0,
            high.key
        );
        high.center += I64Vec2::splat(7);
        let ordered = VeinIndex::new(origin, vec![a, b, high]);
        assert_eq!(ordered.at(index).count(), 3);
        assert_eq!(
            column.winner(p, 100, ordered.at(index)).unwrap().0,
            winning_key
        );
    }
}
