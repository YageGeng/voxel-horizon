//! Amanatides–Woo voxel traversal with exact box tests.

use glam::{IVec3, Vec3};
use voxel_block::{Aabb, Face};

use crate::{RayHit, SolidQuery, VoxelCollider};

/// A half-line from `origin` along `dir`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ray {
    /// Start point.
    pub origin: Vec3,
    /// Direction; need not be normalised.
    pub dir: Vec3,
}

impl Ray {
    /// The same ray with a unit direction, or `None` for a zero
    /// direction.
    #[must_use]
    pub fn normalized(self) -> Option<Ray> {
        Some(Ray {
            origin: self.origin,
            dir: self.dir.try_normalize()?,
        })
    }

    /// Entry distance and entry face against box `b` (slab method), or
    /// `None` when the ray misses or the box lies behind the origin.
    #[must_use]
    pub fn enter(&self, b: &Aabb) -> Option<(f32, Face)> {
        let inv = self.dir.recip();
        let t1 = (b.min - self.origin) * inv;
        let t2 = (b.max - self.origin) * inv;
        let near = t1.min(t2);
        let far = t1.max(t2);
        let t_near = near.max_element();
        let t_far = far.min_element();
        if t_near > t_far || t_far < 0.0 {
            return None;
        }
        // The entry axis is the one whose slab is entered last; moving
        // along +axis means entering through the box's minimum side.
        let axis = near.max_position();
        let mut normal = IVec3::ZERO;
        normal[axis] = if self.dir[axis] > 0.0 { -1 } else { 1 };
        Face::from_normal(normal).map(|face| (t_near.max(0.0), face))
    }

    /// Walks grid cells front to back and intersects the caller's local shapes within reach.
    #[must_use]
    pub fn cast_boxes<'a>(
        self,
        max_dist: f32,
        mut boxes: impl FnMut(IVec3) -> &'a [Aabb],
    ) -> Option<RayHit> {
        let ray = self.normalized()?;
        let Ray { origin, dir } = ray;
        let mut cell = origin.floor().as_ivec3();
        let step = dir.signum().as_ivec3() * IVec3::from(dir.cmpne(Vec3::ZERO));
        let inv = dir.recip().abs();
        // Distance along the ray to the first boundary on each axis.
        let next = Vec3::select(
            dir.cmpgt(Vec3::ZERO),
            cell.as_vec3() + Vec3::ONE - origin,
            origin - cell.as_vec3(),
        );
        // Axes the ray does not move along never cross a boundary; keep
        // them at infinity instead of 0 * inf = NaN.
        let mut t_max =
            Vec3::select(dir.cmpne(Vec3::ZERO), next * inv, Vec3::INFINITY);
        let t_delta = inv;
        let mut t = 0.0;
        while t <= max_dist {
            let hit = boxes(cell)
                .iter()
                .filter_map(|b| ray.enter(&b.translated(cell.as_vec3())))
                .min_by(|a, b| a.0.total_cmp(&b.0));
            if let Some((t_hit, face)) = hit {
                return (t_hit <= max_dist).then(|| RayHit {
                    cell,
                    face,
                    point: origin + dir * t_hit,
                });
            }
            // Advance to the neighbouring cell across the nearest boundary.
            let axis = t_max.min_position();
            t = t_max[axis];
            cell[axis] += step[axis];
            t_max[axis] += t_delta[axis];
        }
        None
    }
}

impl<Q: SolidQuery> VoxelCollider<'_, Q> {
    /// Picks the first selectable shape, including selectable translucent blocks.
    #[must_use]
    pub fn raycast(&self, ray: Ray, max_dist: f32) -> Option<RayHit> {
        ray.cast_boxes(max_dist, |cell| self.query.selection_boxes(cell))
    }
}
