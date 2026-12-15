//! Continuous coverage of opaque, axis-aligned faces on the six cell boundaries.

use std::{
    collections::HashMap,
    hash::{DefaultHasher, Hash, Hasher},
    sync::Arc,
};

use glam::{Vec2, Vec3, Vec3Swizzles};

use crate::Face;

/// A rectangle projected onto a cell side, clipped to the unit square.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct SurfaceRect {
    min: Vec2,
    max: Vec2,
}

impl SurfaceRect {
    /// Tolerance for comparing baked cell coordinates.
    pub(crate) const EPSILON: f32 = 1e-6;

    /// The complete side, used for the runtime occlusion flag.
    pub(crate) const FULL: Self = Self {
        min: Vec2::ZERO,
        max: Vec2::ONE,
    };

    /// Projects the baked quad onto the two tangential axes of its outward cell boundary.
    pub(crate) fn from_quad(side: Face, corners: &[Vec3; 4]) -> Option<Self> {
        let normal = side.normal().as_vec3();
        let plane = normal.element_sum().max(0.0);
        if (corners[0].dot(normal) - plane).abs() > Self::EPSILON {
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

    /// Describes the geometric union as sorted vertical strips, independent of element order or subdivision.
    #[expect(
        clippy::float_cmp,
        reason = "strip merging compares exact baked endpoints to preserve narrow gaps"
    )]
    fn union(mut rects: Vec<Self>) -> Box<[Self]> {
        if rects.len() <= 1 {
            return rects.into_boxed_slice();
        }
        let mut edges: Vec<_> =
            rects.iter().flat_map(|r| [r.min.x, r.max.x]).collect();
        edges.sort_unstable_by(f32::total_cmp);
        edges.dedup();
        rects.sort_unstable_by(|a, b| a.min.y.total_cmp(&b.min.y));
        let mut result: Vec<Self> = Vec::new();
        let mut strip: Vec<Self> = Vec::new();
        let mut previous = 0;
        for &[lo, hi] in edges.array_windows() {
            strip.clear();
            for rect in &rects {
                if rect.min.x >= hi || rect.max.x <= lo {
                    continue;
                }
                if let Some(last) = strip.last_mut()
                    && rect.min.y <= last.max.y
                {
                    last.max.y = last.max.y.max(rect.max.y);
                } else {
                    strip.push(Self {
                        min: Vec2::new(lo, rect.min.y),
                        max: Vec2::new(hi, rect.max.y),
                    });
                }
            }
            // Remove interior x cuts wherever consecutive strips have identical y intervals.
            let (_, tail) = result.split_at_mut(previous);
            if tail.len() == strip.len()
                && tail
                    .iter()
                    .zip(&strip)
                    .all(|(a, b)| a.min.y == b.min.y && a.max.y == b.max.y)
            {
                for rect in tail {
                    rect.max.x = hi;
                }
            } else {
                previous = result.len();
                result.extend_from_slice(&strip);
            }
        }
        result.into_boxed_slice()
    }

    /// Covers successive vertical strips with overlapping rectangles, without double-counting area.
    pub(crate) fn covered_by<'a>(
        self,
        surfaces: impl Iterator<Item = &'a Self> + Clone,
    ) -> bool {
        let eps = Self::EPSILON;
        let mut x = self.min.x;
        while x + eps < self.max.x {
            let mut next_x = self.max.x;
            let mut y = self.min.y;
            while y + eps < self.max.y {
                // The chosen chain covers this strip until its earliest right edge.
                let best = surfaces
                    .clone()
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

impl Hash for SurfaceRect {
    /// Hashes exact finite endpoints, normalizing signed zero to match float equality.
    fn hash<H: Hasher>(&self, state: &mut H) {
        for coord in [self.min.x, self.min.y, self.max.x, self.max.y] {
            state.write_u32(if coord == 0.0 { 0 } else { coord.to_bits() });
        }
    }
}

/// Canonical partial geometry. The fingerprint rejects different shapes before comparing their rectangles.
#[derive(Debug, PartialEq)]
pub(crate) struct PartialSides {
    fingerprint: u64,
    sides: [Box<[SurfaceRect]>; 6],
}

/// Shares equivalent partial geometry across all states baked for one registry.
#[derive(Default)]
pub(super) struct LightShapePool {
    shapes: HashMap<u64, Vec<Arc<PartialSides>>>,
}

impl LightShapePool {
    /// Bakes full sides as flags and interns canonical partial sides once per distinct shape.
    pub(super) fn bake(
        &mut self,
        mut sides: [Vec<SurfaceRect>; 6],
    ) -> ([bool; 6], Option<Arc<PartialSides>>) {
        let full = sides
            .each_ref()
            .map(|side| SurfaceRect::FULL.covered_by(side.iter()));
        for (side, closed) in sides.iter_mut().zip(full) {
            if closed {
                side.clear();
            }
        }
        if sides.iter().all(Vec::is_empty) {
            return (full, None);
        }
        let sides = sides.map(SurfaceRect::union);
        let mut hasher = DefaultHasher::new();
        sides.hash(&mut hasher);
        let fingerprint = hasher.finish();
        let bucket = self.shapes.entry(fingerprint).or_default();
        if let Some(shape) = bucket.iter().find(|s| s.sides == sides) {
            return (full, Some(Arc::clone(shape)));
        }
        let shape = Arc::new(PartialSides { fingerprint, sides });
        bucket.push(Arc::clone(&shape));
        (full, Some(shape))
    }
}

impl PartialSides {
    /// Opposite faces share tangential axes, so their union can be tested without transforming or allocating.
    #[expect(
        clippy::indexing_slicing,
        reason = "each face indexes a six-sided array"
    )]
    pub(crate) fn seals(&self, side: Face, neighbor: &Self) -> bool {
        let a = &self.sides[side.index()];
        let b = &neighbor.sides[side.opposite().index()];
        !a.is_empty()
            && !b.is_empty()
            && SurfaceRect::FULL.covered_by(a.iter().chain(b.iter()))
    }

    /// Check a floor-aligned strip against the same partial rectangles used for light.
    pub(crate) fn covers_strip(&self, side: Face, reach: f32) -> bool {
        // The vertical coordinate is the first projected axis on an east or west face.
        let mut strip = SurfaceRect::FULL;
        match side {
            Face::East | Face::West => strip.max.x = reach,
            Face::North | Face::South => strip.max.y = reach,
            Face::Up | Face::Down => return false,
        }
        self.sides
            .get(side.index())
            .is_some_and(|parts| strip.covered_by(parts.iter()))
    }
}
