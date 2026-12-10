//! Conservative chunk-light demand for an individual ballistic burst.
use bevy::{math::DVec3, prelude::*};
use voxel_chunk::ChunkPos;

use super::{SIDE, TerrainMotion};
use crate::particles::{
    burst::Burst,
    effect::{Launch, Scatter},
};

/// Inclusive chunk bounds reached by this burst; independent of every other emitter in its page.
#[derive(Clone, Copy)]
pub(super) struct LightRegion {
    min: ChunkPos,
    max: ChunkPos,
}

impl LightRegion {
    /// Bounds the emitted centers using their initial locations, velocity ranges, lifetime and gravity.
    pub(super) fn new(burst: &Burst, page: IVec3) -> Self {
        let Launch {
            start: (offset, spread),
            speed: [along, up],
            lateral,
        } = burst.kind.launch();
        let (start_min, start_max, vel_min, vel_max) = match burst.kind {
            Scatter::Break => {
                // The outer lattice centres are 3/8 of the cell from its middle.
                let radial = 0.375 * along.1;
                let side = radial + lateral;
                (
                    Vec3::ZERO,
                    burst.extent,
                    Vec3::new(-side, up.0 - radial, -side),
                    Vec3::new(side, up.1 + radial, side),
                )
            },
            Scatter::Hit | Scatter::Chips => {
                let direction = burst.direction;
                let sideways = if burst.kind == Scatter::Hit {
                    Vec3::ONE - direction.abs()
                } else {
                    Vec3::ONE
                };
                let centre = direction * offset;
                let (slow, fast) = (direction * along.0, direction * along.1);
                (
                    centre - spread * sideways,
                    centre + spread * sideways,
                    slow.min(fast) - lateral * sideways + Vec3::Y * up.0,
                    slow.max(fast) + lateral * sideways + Vec3::Y * up.1,
                )
            },
        };
        let time = burst.kind.lifetime().1;
        let (gravity, step) = (TerrainMotion::GRAVITY, TerrainMotion::MAX_STEP);
        // Contacts can cancel any velocity component. Semi-implicit gravity over bounded steps
        // falls up to g*t*(t+dt)/2; the continuous ballistic peak bounds upward motion.
        let mut lo = start_min + vel_min.min(Vec3::ZERO) * time;
        let mut hi = start_max + vel_max.max(Vec3::ZERO) * time;
        lo.y -= gravity / 2. * time * (time + step);
        hi.y = start_max.y + vel_max.y.max(0.).powi(2) / (2. * gravity);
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
