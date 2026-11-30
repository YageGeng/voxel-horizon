//! Continuous coverage of opaque, axis-aligned faces on the six cell boundaries.

use glam::{Vec2, Vec3, Vec3Swizzles};

use super::FaceQuad;
use crate::Face;

/// A rectangle projected onto a cell side, clipped to the unit square.
#[derive(Clone, Copy)]
pub(super) struct SurfaceRect {
    min: Vec2,
    max: Vec2,
}

impl SurfaceRect {
    /// The complete side, used for the runtime occlusion flag.
    pub(super) const FULL: Self = Self {
        min: Vec2::ZERO,
        max: Vec2::ONE,
    };

    /// Projects the baked quad onto the two tangential axes of its outward cell boundary.
    pub(super) fn from_quad(side: Face, corners: &[Vec3; 4]) -> Option<Self> {
        let normal = side.normal().as_vec3();
        let plane = normal.element_sum().max(0.0);
        if (corners[0].dot(normal) - plane).abs() > FaceQuad::EPSILON {
            return None;
        }
        let mut rect = Self {
            min: Vec2::ONE,
            max: Vec2::ZERO,
        };
        for corner in corners {
            let projected = match side {
                Face::Up | Face::Down => corner.xz(),
                Face::East | Face::West => corner.yz(),
                Face::North | Face::South => corner.xy(),
            }
            .clamp(Vec2::ZERO, Vec2::ONE);
            rect.min = rect.min.min(projected);
            rect.max = rect.max.max(projected);
        }
        rect.min.cmplt(rect.max).all().then_some(rect)
    }

    /// Covers successive vertical strips with overlapping rectangles, without double-counting area.
    pub(super) fn covered_by(self, surfaces: &[Self]) -> bool {
        let eps = FaceQuad::EPSILON;
        let mut x = self.min.x;
        while x + eps < self.max.x {
            let mut next_x = self.max.x;
            let mut y = self.min.y;
            while y + eps < self.max.y {
                // The chosen chain covers this strip until its earliest right edge.
                let best = surfaces
                    .iter()
                    .filter(|r| {
                        r.min.x <= x + eps
                            && r.max.x > x + eps
                            && r.min.y <= y + eps
                            && r.max.y > y + eps
                    })
                    .max_by(|left, right| left.max.y.total_cmp(&right.max.y));
                let Some(rect) = best else { return false };
                y = rect.max.y;
                next_x = next_x.min(rect.max.x);
            }
            x = next_x;
        }
        true
    }
}
