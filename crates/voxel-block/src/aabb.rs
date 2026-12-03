//! Axis-aligned bounding boxes in block units.

use glam::{IVec3, Vec3};

/// An axis-aligned box in block units. Tall collision shapes extend above their cell.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Aabb {
    /// Minimum corner.
    pub min: Vec3,
    /// Maximum corner.
    pub max: Vec3,
}

impl Aabb {
    /// The full unit cell.
    pub const FULL: Aabb = Aabb {
        min: Vec3::ZERO,
        max: Vec3::ONE,
    };

    /// Greatest height by which a baked fence or gate can extend above its owner cell.
    pub const COLLISION_OVERHANG: f32 = 0.5;

    /// Returns the box moved by `by`.
    #[must_use]
    pub fn translated(self, by: Vec3) -> Aabb {
        Aabb {
            min: self.min + by,
            max: self.max + by,
        }
    }

    /// Whether the boxes overlap with positive volume; touching faces do
    /// not count.
    #[must_use]
    pub fn intersects(&self, other: &Aabb) -> bool {
        self.min.cmplt(other.max).all() && other.min.cmplt(self.max).all()
    }

    /// Inclusive lower and exclusive upper owner cells, accounting for tall collision boxes.
    #[must_use]
    pub fn collision_cell_bounds(self) -> (IVec3, IVec3) {
        let mut lo = self.min.floor().as_ivec3();
        if self.min.y - lo.y as f32 <= Self::COLLISION_OVERHANG {
            lo.y = lo.y.saturating_sub(1);
        }
        (lo, self.max.ceil().as_ivec3())
    }

    /// Cells whose baked collision boxes can reach this volume, including half-block fence overhangs.
    pub fn collision_cells(self) -> impl Iterator<Item = IVec3> {
        let (lo, hi) = self.collision_cell_bounds();
        (lo.y..hi.y).flat_map(move |y| {
            (lo.z..hi.z).flat_map(move |z| {
                (lo.x..hi.x).map(move |x| IVec3::new(x, y, z))
            })
        })
    }

    /// Smallest box containing both boxes.
    #[must_use]
    pub fn union(&self, other: &Aabb) -> Aabb {
        Aabb {
            min: self.min.min(other.min),
            max: self.max.max(other.max),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Vec3;

    #[test]
    fn aabb_touching_is_not_intersecting() {
        let a = Aabb::FULL;
        let b = Aabb::FULL.translated(Vec3::X);
        assert!(!a.intersects(&b));
        assert!(a.intersects(&Aabb::FULL.translated(Vec3::splat(0.5))));
    }

    #[test]
    fn union_covers_both() {
        let u = Aabb::FULL.union(&Aabb::FULL.translated(Vec3::Y));
        assert_eq!(
            u,
            Aabb {
                min: Vec3::ZERO,
                max: Vec3::new(1.0, 2.0, 1.0)
            }
        );
    }
}
