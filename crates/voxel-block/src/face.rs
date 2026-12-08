//! Cube faces and right-angle rotations.

use glam::{IVec3, Vec3};
use serde::Deserialize;

/// One of the six axis-aligned faces of a block cell.
#[derive(
    Clone, Copy, Debug, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd,
)]
#[serde(rename_all = "lowercase")]
pub enum Face {
    /// +Y.
    Up,
    /// -Y.
    Down,
    /// -Z.
    North,
    /// +Z.
    South,
    /// +X.
    East,
    /// -X.
    West,
}

impl Face {
    /// All faces, in the order used by [`Face::index`].
    pub const ALL: [Face; 6] = [
        Face::Up,
        Face::Down,
        Face::North,
        Face::South,
        Face::East,
        Face::West,
    ];

    /// Horizontal connection order, clockwise from north.
    pub const HORIZONTAL: [Face; 4] =
        [Face::North, Face::East, Face::South, Face::West];

    /// Unit outward normal of the face.
    #[must_use]
    pub const fn normal(self) -> IVec3 {
        match self {
            Face::Up => IVec3::Y,
            Face::Down => IVec3::NEG_Y,
            Face::North => IVec3::NEG_Z,
            Face::South => IVec3::Z,
            Face::East => IVec3::X,
            Face::West => IVec3::NEG_X,
        }
    }

    /// Right and up for an upright quad viewed from outside the face.
    /// Their cross product points along the outward normal.
    #[must_use]
    pub const fn basis(self) -> (Vec3, Vec3) {
        match self {
            Face::Up => (Vec3::X, Vec3::NEG_Z),
            Face::Down => (Vec3::X, Vec3::Z),
            Face::North => (Vec3::NEG_X, Vec3::Y),
            Face::South => (Vec3::X, Vec3::Y),
            Face::East => (Vec3::NEG_Z, Vec3::Y),
            Face::West => (Vec3::Z, Vec3::Y),
        }
    }

    /// Bits for the quad edges this face outlines, in corner order. An edge shared with
    /// another present side belongs to the earlier of the two in [`Face::ALL`] order; an
    /// exposed edge always belongs to its face.
    pub(crate) fn outline_edges(self, present: u8) -> u8 {
        let (right, up) = self.basis();
        let mut edges = 0;
        for (edge, normal) in [-up, right, up, -right].into_iter().enumerate() {
            let adjacent = Self::from_normal(normal.as_ivec3())
                .expect("face bases are axis-aligned unit vectors");
            if present & (1 << adjacent.index()) == 0 || self < adjacent {
                edges |= 1 << edge;
            }
        }
        edges
    }

    /// The face pointing the other way.
    #[must_use]
    pub const fn opposite(self) -> Face {
        match self {
            Face::Up => Face::Down,
            Face::Down => Face::Up,
            Face::North => Face::South,
            Face::South => Face::North,
            Face::East => Face::West,
            Face::West => Face::East,
        }
    }

    /// Position of the face in [`Face::ALL`], for per-face lookup tables.
    #[must_use]
    pub const fn index(self) -> usize {
        self as usize
    }

    /// Finds the face whose normal equals `normal`, if it is axis-aligned.
    #[must_use]
    pub fn from_normal(normal: IVec3) -> Option<Face> {
        Face::ALL.into_iter().find(|f| f.normal() == normal)
    }

    /// Applies `rotate_x` and then `rotate_y` to the face direction.
    #[must_use]
    pub fn rotated(self, rotate_x: Quarter, rotate_y: Quarter) -> Face {
        let n = self.normal().as_vec3();
        let n = rotate_x.rotate_point(Axis::X, n, Vec3::ZERO);
        let n = rotate_y.rotate_point(Axis::Y, n, Vec3::ZERO);
        // Right-angle rotations of a unit axis stay on an axis, so the
        // lookup always succeeds; fall back to the input defensively.
        Face::from_normal(n.round().as_ivec3()).unwrap_or(self)
    }
}

/// A coordinate axis.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Axis {
    /// The X axis.
    X,
    /// The Y axis.
    Y,
    /// The Z axis.
    Z,
}

impl Axis {
    /// Unit vector along the axis.
    #[must_use]
    pub const fn unit(self) -> Vec3 {
        match self {
            Axis::X => Vec3::X,
            Axis::Y => Vec3::Y,
            Axis::Z => Vec3::Z,
        }
    }
}

/// A rotation by a multiple of 90 degrees.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum Quarter {
    /// No rotation.
    #[default]
    R0,
    /// 90 degrees.
    R90,
    /// 180 degrees.
    R180,
    /// 270 degrees.
    R270,
}

/// Error for a rotation angle that is not 0, 90, 180 or 270.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
#[error("rotation {0} is not a multiple of 90")]
pub struct InvalidQuarter(pub u16);

impl TryFrom<u16> for Quarter {
    type Error = InvalidQuarter;

    /// Accepts only 0, 90, 180 and 270 degrees.
    fn try_from(degrees: u16) -> Result<Self, Self::Error> {
        match degrees {
            0 => Ok(Quarter::R0),
            90 => Ok(Quarter::R90),
            180 => Ok(Quarter::R180),
            270 => Ok(Quarter::R270),
            other => Err(InvalidQuarter(other)),
        }
    }
}

impl Quarter {
    /// Number of 90 degree steps.
    pub(crate) const fn steps(self) -> u8 {
        self as u8
    }

    /// Rotates `p` around `center` about `axis`.
    ///
    /// One step maps, relative to the center: about X `(x, y, z) ->
    /// (x, z, -y)` (Up turns North); about Y `(x, y, z) -> (-z, y, x)`
    /// (North turns East, clockwise seen from above); about Z
    /// `(x, y, z) -> (y, -x, z)`. Only swaps and sign flips are used, so
    /// grid-aligned points stay exact.
    #[must_use]
    pub fn rotate_point(self, axis: Axis, p: Vec3, center: Vec3) -> Vec3 {
        let mut d = p - center;
        for _ in 0..self.steps() {
            d = match axis {
                Axis::X => Vec3::new(d.x, d.z, -d.y),
                Axis::Y => Vec3::new(-d.z, d.y, d.x),
                Axis::Z => Vec3::new(d.y, -d.x, d.z),
            };
        }
        center + d
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::IVec3;

    #[test]
    fn face_opposite_and_normals() {
        assert_eq!(Face::North.normal(), IVec3::NEG_Z);
        assert_eq!(Face::East.opposite(), Face::West);
    }

    #[test]
    fn rotate_y_90_maps_north_to_east() {
        assert_eq!(Face::North.rotated(Quarter::R0, Quarter::R90), Face::East);
        assert_eq!(Face::Up.rotated(Quarter::R0, Quarter::R90), Face::Up);
    }

    #[test]
    fn rotate_x_90_maps_up_to_north() {
        assert_eq!(Face::Up.rotated(Quarter::R90, Quarter::R0), Face::North);
    }

    #[test]
    fn quarter_rejects_non_right_angles() {
        assert!(matches!(Quarter::try_from(45), Err(InvalidQuarter(45))));
        assert!(matches!(Quarter::try_from(270), Ok(Quarter::R270)));
    }

    #[test]
    fn rotate_point_turns_around_center() {
        let c = glam::Vec3::splat(0.5);
        let p = glam::Vec3::new(0.5, 0.5, 0.0);
        let r = Quarter::R90.rotate_point(Axis::Y, p, c);
        assert!((r - glam::Vec3::new(1.0, 0.5, 0.5)).length() < 1e-6);
    }
}
