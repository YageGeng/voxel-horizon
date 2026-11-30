//! Axis-aligned bounding boxes in block units.

use glam::Vec3;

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
