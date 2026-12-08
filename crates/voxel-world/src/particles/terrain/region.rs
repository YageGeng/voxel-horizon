//! Conservative chunk-light demand for an individual ballistic burst.
use bevy::{math::DVec3, prelude::*};
use voxel_chunk::ChunkPos;

use super::SIDE;
use crate::particles::{burst::Burst, effect::Scatter};

/// Inclusive chunk bounds reached by this burst; independent of every other emitter in its page.
#[derive(Clone, Copy)]
pub(super) struct LightRegion {
    min: ChunkPos,
    max: ChunkPos,
}

impl LightRegion {
    /// Bounds the emitted centers using their initial locations, velocity ranges, lifetime and gravity.
    pub(super) fn new(burst: &Burst, page: IVec3) -> Self {
        let (start_min, start_max, vel_min, vel_max) = match burst.kind {
            // The outer lattice center is 3/8 from the middle; radial speed is at most four.
            Scatter::Break => (
                Vec3::ZERO,
                burst.extent,
                Vec3::new(-2., 0., -2.),
                Vec3::new(2., 4.5, 2.),
            ),
            Scatter::Hit => {
                let normal = burst.direction;
                let lateral = Vec3::ONE - normal.abs();
                let offset = normal * (0.01 + 1. / 32.);
                (
                    offset - 0.12 * lateral,
                    offset + 0.12 * lateral,
                    (normal * 0.6).min(normal * 1.2) - lateral * 0.6
                        + Vec3::Y * 0.8,
                    (normal * 0.6).max(normal * 1.2)
                        + lateral * 0.6
                        + Vec3::Y * 1.6,
                )
            }
            Scatter::Chips => {
                let away = burst.direction;
                (
                    Vec3::splat(-0.004),
                    Vec3::splat(0.004),
                    (away * 0.15).min(away * 0.35) - Vec3::splat(0.1)
                        + Vec3::Y * 0.1,
                    (away * 0.15).max(away * 0.35)
                        + Vec3::splat(0.1)
                        + Vec3::Y * 0.3,
                )
            }
        };
        let time = burst.kind.lifetime().1;
        // Contacts can cancel any velocity component. Semi-implicit gravity over dt <= 0.05
        // falls up to g*t*(t+dt)/2; the continuous ballistic peak bounds upward motion.
        let mut lo = start_min + vel_min.min(Vec3::ZERO) * time;
        let mut hi = start_max + vel_max.max(Vec3::ZERO) * time;
        lo.y -= 8. * time * (time + 0.05);
        hi.y = start_max.y + vel_max.y.max(0.).powi(2) / 32.;
        let page_min = page.as_dvec3();
        let page_max = page_min + DVec3::splat(f64::from(SIDE - 1));
        let chunk = |offset: Vec3| {
            let cell = (burst.origin + offset.as_dvec3())
                .floor()
                .clamp(page_min, page_max);
            ChunkPos::from_world(cell.as_ivec3()).0
        };
        Self {
            min: chunk(lo),
            max: chunk(hi),
        }
    }

    /// Visits only valid chunks occupied by this burst over its lifetime.
    pub(super) fn chunks(self) -> impl Iterator<Item = ChunkPos> {
        (self.min.0.y..=self.max.0.y)
            .flat_map(move |y| {
                (self.min.0.z..=self.max.0.z).flat_map(move |z| {
                    (self.min.0.x..=self.max.0.x)
                        .map(move |x| ChunkPos(IVec3::new(x, y, z)))
                })
            })
            .filter(|p| p.in_world())
    }
}
