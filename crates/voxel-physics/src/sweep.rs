//! Axis-separated AABB sweeps.

use glam::{BVec3, IVec3, Vec3};
use voxel_block::Aabb;

use crate::{SolidQuery, Sweep, VoxelCollider};

impl<Q: SolidQuery> VoxelCollider<'_, Q> {
    /// Moves `body` by `delta`, one axis at a time (Y, X, Z), stopping
    /// [`Sweep::SKIN`] short of any collision box in front of it.
    ///
    /// Boxes the body already overlaps are ignored, so a body is never
    /// pushed out of geometry, only kept from entering it.
    #[must_use]
    pub fn sweep(&self, body: Aabb, delta: Vec3) -> Sweep {
        let mut body = body;
        let mut moved = Vec3::ZERO;
        let mut blocked = BVec3::FALSE;
        for axis in [1, 0, 2] {
            let wanted = delta[axis];
            if wanted.abs() < f32::EPSILON {
                continue;
            }
            let allowed = self.clip_axis(&body, axis, wanted);
            blocked.set(axis, (allowed - wanted).abs() > f32::EPSILON);
            let mut step = Vec3::ZERO;
            step[axis] = allowed;
            body = body.translated(step);
            moved[axis] = allowed;
        }
        Sweep {
            delta: moved,
            blocked,
        }
    }

    /// How far `body` may move along `axis` towards `wanted`.
    fn clip_axis(&self, body: &Aabb, axis: usize, wanted: f32) -> f32 {
        let mut step = Vec3::ZERO;
        step[axis] = wanted;
        let swept = body.union(&body.translated(step));
        let lo = swept.min.floor().as_ivec3();
        let hi = swept.max.ceil().as_ivec3();
        let mut motion = AxisMove {
            axis,
            allowed: wanted,
        };
        // A Java fence can project half a block above its owning cell. Only
        // visit that extra row when the swept body could reach the overhang.
        let bottom = if swept.min.y - lo.y as f32 <= 0.5 {
            lo.y.saturating_sub(1)
        } else {
            lo.y
        };
        for y in bottom..hi.y {
            for z in lo.z..hi.z {
                for x in lo.x..hi.x {
                    let cell = IVec3::new(x, y, z);
                    for b in self.query.collision_boxes(cell) {
                        motion.clip(body, &b.translated(cell.as_vec3()));
                    }
                }
            }
        }
        motion.allowed
    }
}

/// Movement of a body along one axis, shortened by obstacles.
struct AxisMove {
    /// Axis index (0 = x, 1 = y, 2 = z).
    axis: usize,
    /// Signed distance still allowed.
    allowed: f32,
}

impl AxisMove {
    /// Tolerance for "already touching" comparisons.
    const EPSILON: f32 = 1e-5;

    /// Shortens the move so `body` stops [`Sweep::SKIN`] before `obstacle`.
    fn clip(&mut self, body: &Aabb, obstacle: &Aabb) {
        let (axis, b) = (self.axis, obstacle);
        // Only boxes overlapping on the other two axes can be hit.
        let overlaps = (0..3).filter(|a| *a != axis).all(|a| {
            b.min[a] < body.max[a] - Self::EPSILON
                && body.min[a] < b.max[a] - Self::EPSILON
        });
        if !overlaps {
            return;
        }
        if self.allowed > 0.0 && b.min[axis] >= body.max[axis] - Self::EPSILON {
            let gap = b.min[axis] - body.max[axis] - Sweep::SKIN;
            self.allowed = self.allowed.min(gap.max(0.0));
        } else if self.allowed < 0.0
            && b.max[axis] <= body.min[axis] + Self::EPSILON
        {
            let gap = b.max[axis] - body.min[axis] + Sweep::SKIN;
            self.allowed = self.allowed.max(gap.min(0.0));
        }
    }
}
