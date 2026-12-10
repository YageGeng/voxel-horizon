//! Integer cross sections used both to validate banks and to carve the published wet footprint.

use super::Point;
use glam::Vec2;
use typed_builder::TypedBuilder;

/// A short channel or lake represented by inclusive spans perpendicular to its main axis.
#[derive(TypedBuilder)]
pub(super) struct Footprint {
    origin: Point,
    along_x: bool,
    step: i32,
    first: i32,
    rows: Vec<(i32, i32)>,
}

/// A local cubic joining neighboring coarse anchors with the shared tangent at either confluence.
#[derive(Clone, Copy)]
pub(super) struct Channel {
    pub(super) a: Point,
    pub(super) b: Point,
    pub(super) tangents: [Vec2; 2],
}

impl Channel {
    /// Constructs a straight-tangent fallback, also used to validate candidate ocean mouths.
    pub(super) fn direct(a: Point, b: Point) -> Self {
        let direction = Vec2::new((b.0 - a.0) as f32, (b.1 - a.1) as f32)
            .normalize_or_zero();
        Self {
            a,
            b,
            tangents: [direction; 2],
        }
    }

    /// Samples midpoint displacement in local coordinates so extreme world coordinates retain block precision.
    pub(super) fn offset(&self, t: f32, bend: i32) -> Vec2 {
        let chord = Vec2::new(
            (self.b.0 - self.a.0) as f32,
            (self.b.1 - self.a.1) as f32,
        );
        let u = 1. - t;
        let handles = chord.length() * 0.36;
        // The extra valley offset vanishes with its derivative at both ends, preserving shared junction tangents.
        let normal = chord.normalize_or_zero().perp();
        chord * (3. * u * t * t + t * t * t)
            + self.tangents[0] * (3. * u * u * t * handles)
            - self.tangents[1] * (3. * u * t * t * handles)
            + normal * (16. * u * u * t * t * bend as f32)
    }
}

impl Footprint {
    /// Sweeps circular cross sections over a cubic centerline, including diagonal and nearly tangent bends.
    pub(super) fn channel(curve: Channel, radius: i32, bend: i32) -> Self {
        let a = curve.a;
        let (dx, dz) = (curve.b.0 - a.0, curve.b.1 - a.1);
        let along_x = dx.abs() >= dz.abs();
        let major = if along_x { dx } else { dz };
        let length = major.abs();
        let step = major.signum();
        let mut centers = Vec::new();
        let steps = length * 3;
        for i in 0..=steps {
            let point = curve
                .offset(i as f32 / steps as f32, bend)
                .round()
                .as_ivec2();
            let row = if along_x {
                (point.x * step, point.y)
            } else {
                (point.y * step, point.x)
            };
            if centers.last() != Some(&row) {
                centers.push(row);
            }
        }
        let first = centers.iter().map(|p| p.0).min().unwrap_or(0) - radius;
        let last = centers.iter().map(|p| p.0).max().unwrap_or(length) + radius;
        let mut rows = vec![
            (i32::MAX, i32::MIN);
            (last - first + 1).unsigned_abs() as usize
        ];
        // Taking the union of disks keeps width measured perpendicular to the flow, including on diagonal reaches.
        for (t, c) in centers {
            for d in -radius..=radius {
                let half = (radius * radius - d * d).isqrt();
                if let Some(row) =
                    rows.get_mut((t + d - first).unsigned_abs() as usize)
                {
                    row.0 = row.0.min(c - half);
                    row.1 = row.1.max(c + half);
                }
            }
        }
        Self::builder()
            .origin(a)
            .along_x(along_x)
            .step(step)
            .first(first)
            .rows(rows)
            .build()
    }

    /// Builds a closed asymmetric lake whose longest radius fits inside the reserved 3x3 cells.
    pub(super) fn lake(origin: Point, hash: u64) -> Self {
        let x = 20 + (hash % 7) as i32;
        let z = 14 + ((hash >> 8) % 7) as i32;
        let shear = ((hash >> 16) % 9) as i32 - 4;
        let rows = (-x..=x)
            .map(|t| {
                let half = ((x * x - t * t) * z * z).isqrt() / x;
                let mid = shear * t.abs() / x + 3 * (x * x - t * t) / (x * x);
                (mid - half, mid + half)
            })
            .collect();
        Self::builder()
            .origin(origin)
            .along_x(true)
            .step(1)
            .first(-x)
            .rows(rows)
            .build()
    }

    /// Converts one local cross-section sample into world coordinates.
    fn at(&self, t: i32, cross: i32) -> Point {
        let (dx, dz) = if self.along_x {
            (t * self.step, cross)
        } else {
            (cross, t * self.step)
        };
        (
            self.origin.0.saturating_add(dx),
            self.origin.1.saturating_add(dz),
        )
    }

    /// Visits the complete four-connected exterior, including outside corners around varying widths.
    pub(super) fn rim(&self, mut visit: impl FnMut(Point)) {
        self.banks(|p, _| visit(p));
    }

    /// Associates each dry bank sample with the wet cross section that it contains.
    pub(super) fn banks(&self, mut visit: impl FnMut(Point, i32)) {
        for (index, &(left, right)) in self.rows.iter().enumerate() {
            let t = self.first + index as i32;
            visit(self.at(t, left - 1), t);
            visit(self.at(t, right + 1), t);
            for (offset, prev) in [
                (-1, index.checked_sub(1).and_then(|i| self.rows.get(i))),
                (1, self.rows.get(index + 1)),
            ] {
                match prev {
                    Some(&(a, b)) => {
                        for x in left..=right.min(a - 1) {
                            visit(self.at(t + offset, x), t);
                        }
                        for x in left.max(b + 1)..=right {
                            visit(self.at(t + offset, x), t);
                        }
                    },
                    None => {
                        for x in left..=right {
                            visit(self.at(t + offset, x), t);
                        }
                    },
                }
            }
        }
    }

    /// Samples the middle of every cross section to limit excavation along the proposed path.
    pub(super) fn centers(&self, mut visit: impl FnMut(Point, i32)) {
        for (i, &(a, b)) in self.rows.iter().enumerate() {
            let t = self.first + i as i32;
            visit(self.at(t, (a + b) / 2), t);
        }
    }

    /// Visits each wet world column once with along-channel progress and depth from the lateral edge.
    pub(super) fn wet(&self, mut visit: impl FnMut(Point, i32, i32)) {
        for (index, &(left, right)) in self.rows.iter().enumerate() {
            let t = self.first + index as i32;
            for x in left..=right {
                visit(self.at(t, x), t, (x - left).min(right - x));
            }
        }
    }
}
