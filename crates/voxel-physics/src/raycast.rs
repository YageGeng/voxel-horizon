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
        // A parallel axis rejects an outside origin and otherwise contributes
        // no limit. In particular, an origin on a face gives 0 * inf below.
        let parallel = self.dir.cmpeq(Vec3::ZERO);
        if parallel.any() {
            let outside = self.origin.cmplt(b.min) | self.origin.cmpgt(b.max);
            if parallel.all() || (parallel & outside).any() {
                return None;
            }
        }
        let inv = self.dir.recip();
        let t1 = (b.min - self.origin) * inv;
        let t2 = (b.max - self.origin) * inv;
        let near = Vec3::select(parallel, Vec3::NEG_INFINITY, t1.min(t2));
        let far = Vec3::select(parallel, Vec3::INFINITY, t1.max(t2));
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

    /// Only visit owners that can protrude into this segment of the
    /// current cell. Tall tips reach up, never down through their support.
    fn owners(
        self,
        cell: IVec3,
        enter: f32,
        exit: f32,
    ) -> impl Iterator<Item = IVec3> {
        let local = self.origin - cell.as_vec3();
        let a = local + self.dir * enter;
        let b = local + self.dir * exit;
        let overhang = voxel_block::plant::OVERHANG;
        let lo = -IVec3::from(a.min(b).cmple(overhang));
        let hi = IVec3::from(a.max(b).cmpge(Vec3::ONE - overhang));
        // Prefer the cell itself on exact ties. A boundary cell may
        // also be touched by a diagonally adjacent plant.
        let neighbors = (lo.y..=0).flat_map(move |y| {
            (lo.z..=hi.z).flat_map(move |z| {
                (lo.x..=hi.x).map(move |x| IVec3::new(x, y, z))
            })
        });
        std::iter::once(IVec3::ZERO)
            .chain(neighbors.filter(|&d| d != IVec3::ZERO))
    }

    /// Walks grid cells front to back and intersects the caller's local shapes within reach.
    #[must_use]
    pub fn cast_boxes<'a>(
        self,
        max_dist: f32,
        mut boxes: impl FnMut(IVec3) -> &'a [Aabb],
    ) -> Option<RayHit> {
        // Geometry-only callers use the same traversal without carrying any model data.
        self.cast_with(max_dist, |cell| Some((boxes(cell), ())))
            .map(|(hit, ())| hit)
    }

    /// Return the nearest hit together with the data that supplied its bounds.
    /// Neighboring plants can protrude into a cell, so retain the winning owner.
    #[must_use]
    pub fn cast_with<'a, T: Copy>(
        self,
        max_dist: f32,
        mut query: impl FnMut(IVec3) -> Option<(&'a [Aabb], T)>,
    ) -> Option<(RayHit, T)> {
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
            let axis = t_max.min_position();
            let end = t_max[axis].min(max_dist);
            let mut hit = None;
            for offset in ray.owners(cell, t, end) {
                let owner = cell.saturating_add(offset);
                let Some((boxes, data)) = query(owner) else {
                    continue;
                };
                for bounds in boxes {
                    // Exclude adjacent ordinary blocks touching only a plane.
                    if offset != IVec3::ZERO
                        && !bounds
                            .translated(offset.as_vec3())
                            .intersects(&Aabb::FULL)
                    {
                        continue;
                    }
                    if let Some((distance, face)) =
                        ray.enter(&bounds.translated(owner.as_vec3()))
                        && distance <= end
                        && hit.is_none_or(|(best, _, _, _)| distance < best)
                    {
                        hit = Some((distance, owner, face, data));
                    }
                }
            }
            if let Some((distance, owner, face, data)) = hit {
                let hit = RayHit {
                    cell: owner,
                    face,
                    point: origin + dir * distance,
                };
                return Some((hit, data));
            }
            // Advance only after all overhanging neighbors have competed.
            t = t_max[axis];
            cell[axis] = cell[axis].checked_add(step[axis])?;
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Looking straight across a tall tip must work on either side of its
    /// selection box, including when one coordinate lies exactly on a face.
    #[test]
    fn parallel_rays_keep_both_edges_of_a_cross_cell_tip() {
        let bounds = [Aabb {
            min: Vec3::new(0.25, 0., 0.25),
            max: Vec3::new(0.75, 1.25, 0.75),
        }];
        for x in [0.24, 0.25, 0.75, 0.76] {
            let ray = Ray {
                origin: Vec3::new(x, 1.125, 2.),
                dir: Vec3::NEG_Z,
            };
            let hit = ray.cast_boxes(2., |cell| {
                if cell == IVec3::ZERO { &bounds } else { &[] }
            });
            assert_eq!(
                hit.map(|hit| (hit.cell, hit.face)),
                (0.25..=0.75)
                    .contains(&x)
                    .then_some((IVec3::ZERO, Face::South)),
                "x = {x}",
            );
        }
    }

    /// Both axes overhang on a negative seam. Keep the original root for drops.
    #[test]
    fn neighbors_compete_for_the_first_hit_and_respect_reach() {
        let tip = [Aabb {
            min: Vec3::new(0.1, 0., 0.2),
            max: Vec3::new(1.04, 1.24, 1.04),
        }];
        let root = IVec3::new(-1, 0, -1);
        let ray = Ray {
            origin: Vec3::new(0.02, 1.15, 2.),
            dir: Vec3::NEG_Z,
        };
        // A later candidate must not replace the model associated with a nearer hit.
        let pick = |blocked: bool, reach: f32| {
            ray.cast_with(reach, |cell| {
                if cell == root {
                    Some((tip.as_slice(), "plant"))
                } else if blocked && cell == IVec3::Y {
                    Some((&[Aabb::FULL], "wall"))
                } else {
                    None
                }
            })
        };
        let (hit, model) = pick(false, 2.).unwrap();
        assert_eq!((hit.cell, model), (root, "plant"));
        assert!(pick(false, 1.95).is_none());
        let (hit, model) = pick(true, 2.).unwrap();
        assert_eq!((hit.cell, model), (IVec3::Y, "wall"));
    }
}
