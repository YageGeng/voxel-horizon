//! Straight-line clearance for a moving camera lens.

use glam::{IVec3, Vec3};
use voxel_block::Aabb;

use crate::{Ray, SolidQuery, Sweep, VoxelCollider};

impl<Q: SolidQuery> VoxelCollider<'_, Q> {
    /// Returns the straight-line travel available to a cube centered on the ray.
    /// Expanding the obstacles preserves the ray direction at diagonal contacts.
    #[must_use]
    pub fn clearance(&self, ray: Ray, length: f32, radius: f32) -> f32 {
        let Some(ray) = ray.normalized() else {
            return 0.;
        };
        let allowed = length.max(0.);
        if allowed == 0. {
            return 0.;
        }
        LensCast {
            ray,
            extent: Vec3::splat(radius.max(Sweep::SKIN)),
            allowed,
        }
        .travel(self.query)
    }
}

/// A moving camera lens and the travel still available to it.
struct LensCast {
    ray: Ray,
    extent: Vec3,
    allowed: f32,
}

impl LensCast {
    /// Visits disjoint owner-cell layers from front to back and clips the lens to contacts.
    fn travel(mut self, query: &impl SolidQuery) -> f32 {
        let (ray, extent) = (self.ray, self.extent);
        let lens = Aabb {
            min: ray.origin - extent,
            max: ray.origin + extent,
        };
        let motion = ray.dir * self.allowed;
        let (lo, hi) =
            lens.union(&lens.translated(motion)).collision_cell_bounds();

        // Each owner belongs to exactly one layer. The fastest-moving axis gives
        // the smallest cross section for diagonal motion without a candidate list.
        let axis = ray.dir.abs().max_position();
        let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
        let axial = ray.dir[u] == 0. && ray.dir[v] == 0.;
        let inv = ray.dir[axis].recip();
        let forward = inv > 0.;
        let height = if axis == 1 {
            1. + Aabb::COLLISION_OVERHANG
        } else {
            1.
        };
        let mut layers = lo[axis]..hi[axis];
        // Round the transverse footprint outward so an exact edge/corner contact
        // survives projection and cell rounding. The full sweep still bounds it.
        let padding = (ray.origin.abs() + motion.abs() + extent + Vec3::ONE)
            * (4. * f32::EPSILON);
        while let Some(layer) = if forward {
            layers.next()
        } else {
            layers.next_back()
        } {
            let near = (layer as f32 - extent[axis] - ray.origin[axis]) * inv;
            let far =
                (layer as f32 + height + extent[axis] - ray.origin[axis]) * inv;
            let (entry, exit) = if forward { (near, far) } else { (far, near) };
            // `allowed` already includes the skin, so the raw hit can be one skin farther.
            let limit = self.allowed + Sweep::SKIN;
            if entry > limit {
                break;
            }
            // An axis-aligned cast has the same footprint in every layer.
            let (from, to) = if axial {
                (lo, hi)
            } else {
                let a = ray.origin + ray.dir * entry.max(0.);
                let b = ray.origin + ray.dir * exit.clamp(0., limit);
                let slice = Aabb {
                    min: a.min(b) - extent - padding,
                    max: a.max(b) + extent + padding,
                };
                let (from, to) = slice.collision_cell_bounds();
                (from.max(lo), to.min(hi))
            };
            let mut cell = lo;
            cell[axis] = layer;
            for i in from[u]..to[u] {
                cell[u] = i;
                for j in from[v]..to[v] {
                    cell[v] = j;
                    self.clip_cell(cell, query.collision_boxes(cell));
                    if self.allowed == 0. {
                        return 0.;
                    }
                }
            }
        }
        self.allowed
    }

    /// Clips the remaining straight-line travel against the actual boxes in one owner cell.
    fn clip_cell(&mut self, cell: IVec3, shapes: &[Aabb]) {
        for shape in shapes {
            let world = shape.translated(cell.as_vec3());
            let expanded = Aabb {
                min: world.min - self.extent,
                max: world.max + self.extent,
            };
            if let Some((hit, _)) = self.ray.enter(&expanded) {
                self.allowed = self.allowed.min((hit - Sweep::SKIN).max(0.));
            }
        }
    }
}
