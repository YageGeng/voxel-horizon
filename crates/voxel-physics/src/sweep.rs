//! Axis-separated AABB sweeps.

use glam::{BVec3, Vec3};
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

    /// Finds the shortest axial escape from newly overlapping shapes. No escape rejects the edit.
    #[must_use]
    pub fn separation(&self, body: Aabb) -> Option<Vec3> {
        let mut positive = Vec3::ZERO;
        let mut negative = Vec3::ZERO;
        self.visit_boxes(body, |obstacle| {
            if body.intersects(&obstacle) {
                positive = positive.max(obstacle.max - body.min + Sweep::SKIN);
                negative = negative.min(obstacle.min - body.max - Sweep::SKIN);
            }
        });
        if positive == Vec3::ZERO {
            return Some(Vec3::ZERO);
        }
        // Try the least displacement first, including the full height of gates and fences.
        let mut moves = [
            Vec3::Y * positive.y,
            Vec3::X * positive.x,
            Vec3::Z * positive.z,
            Vec3::X * negative.x,
            Vec3::Z * negative.z,
            Vec3::Y * negative.y,
        ];
        moves.sort_by(|a, b| a.length_squared().total_cmp(&b.length_squared()));
        moves.into_iter().find(|&offset| {
            let target = body.translated(offset);
            let mut blocked = false;
            self.visit_boxes(target, |b| blocked |= target.intersects(&b));
            !blocked
        })
    }

    /// Sweeps a grounded body, trying a step when a low obstacle clips horizontal travel.
    #[must_use]
    pub fn sweep_with_step(
        &self,
        body: Aabb,
        delta: Vec3,
        height: f32,
    ) -> Sweep {
        let flat = self.sweep(body, delta);
        // Require actual support this tick; a jumping or falling body keeps its ordinary sweep.
        if height <= 0.0
            || delta.y >= 0.0
            || !flat.blocked.y
            || !(flat.blocked.x || flat.blocked.z)
        {
            return flat;
        }
        let grounded = body.translated(Vec3::Y * flat.delta.y);
        let horizontal = delta.with_y(0.0);
        let clearance = self.clip_axis(&grounded, 1, height + Sweep::SKIN);
        let footprint = Aabb {
            min: grounded.min,
            max: grounded.max.with_y(grounded.min.y + clearance),
        };
        // Try real ledge heights, lowest first, so a low ceiling can admit a half-height step.
        let mut rises = Vec::new();
        self.visit_boxes(
            footprint.union(&footprint.translated(horizontal)),
            |b| {
                let rise = b.max.y - grounded.min.y + Sweep::SKIN;
                if rise > Sweep::SKIN && rise <= clearance {
                    rises.push(rise);
                }
            },
        );
        rises.sort_unstable_by(f32::total_cmp);
        rises.dedup();
        let mut best = flat;
        for rise in rises {
            let raised = grounded.translated(Vec3::Y * rise);
            let across = self.sweep(raised, horizontal);
            if across.delta.length_squared()
                <= best.delta.with_y(0.0).length_squared()
            {
                continue;
            }
            // An obstacle beside the route can supply a candidate height, but only the
            // landing sweep can establish that the destination actually supports the body.
            let down =
                self.clip_axis(&raised.translated(across.delta), 1, -rise);
            if rise + down > AxisMove::EPSILON {
                best = Sweep {
                    delta: across.delta.with_y(flat.delta.y + rise + down),
                    blocked: BVec3::new(
                        across.blocked.x,
                        true,
                        across.blocked.z,
                    ),
                };
                if !across.blocked.any() {
                    break;
                }
            }
        }
        best
    }

    /// How far `body` may move along `axis` towards `wanted`.
    fn clip_axis(&self, body: &Aabb, axis: usize, wanted: f32) -> f32 {
        let mut step = Vec3::ZERO;
        step[axis] = wanted;
        let swept = body.union(&body.translated(step));
        let mut motion = AxisMove {
            axis,
            allowed: wanted,
        };
        self.visit_boxes(swept, |b| motion.clip(body, &b));
        motion.allowed
    }

    /// Visits world-space collision boxes from cells that can reach the swept volume.
    fn visit_boxes(&self, swept: Aabb, mut visit: impl FnMut(Aabb)) {
        for cell in swept.collision_cells() {
            for b in self.query.collision_boxes(cell) {
                visit(b.translated(cell.as_vec3()));
            }
        }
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
