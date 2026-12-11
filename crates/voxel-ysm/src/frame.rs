//! YSM's frame. Bedrock files author points in pixels and rotations in degrees; YSM turns
//! them into blocks and radians with X (and the X and Y turns) negated, and applies a
//! rotation's axes X, then Y, then Z.

use glam::{EulerRot, Quat, Vec3};

/// Conversions into and math within YSM's frame.
pub(crate) trait YsmFrame {
    /// A Bedrock point in pixels as blocks with X negated.
    fn bedrock_point(self) -> Vec3;

    /// A Bedrock rotation in degrees as radians with X and Y negated.
    fn bedrock_rotation(self) -> Vec3;

    /// The Bedrock point in pixels of a point in YSM's frame: [`Self::bedrock_point`]
    /// undone.
    fn to_bedrock_point(self) -> Vec3;

    /// The Bedrock rotation in degrees of a rotation in YSM's frame:
    /// [`Self::bedrock_rotation`] undone.
    fn to_bedrock_rotation(self) -> Vec3;

    /// The quaternion of a rotation in YSM's frame.
    fn euler_quat(self) -> Quat;

    /// Blends toward rotation `to` by `t` the way YSM does: both as quaternions (taking the
    /// short way round), normalized lerp, back to angles.
    fn euler_nlerp(self, to: Vec3, t: f32) -> Vec3;
}

impl YsmFrame for Vec3 {
    fn bedrock_point(self) -> Vec3 {
        Vec3::new(-self.x, self.y, self.z) / 16.
    }

    fn bedrock_rotation(self) -> Vec3 {
        Vec3::new(
            -self.x.to_radians(),
            -self.y.to_radians(),
            self.z.to_radians(),
        )
    }

    fn to_bedrock_point(self) -> Vec3 {
        Vec3::new(-self.x, self.y, self.z) * 16.
    }

    fn to_bedrock_rotation(self) -> Vec3 {
        Vec3::new(
            -self.x.to_degrees(),
            -self.y.to_degrees(),
            self.z.to_degrees(),
        )
    }

    fn euler_quat(self) -> Quat {
        Quat::from_euler(EulerRot::ZYX, self.z, self.y, self.x)
    }

    fn euler_nlerp(self, to: Vec3, t: f32) -> Vec3 {
        let (a, b) = (self.euler_quat(), to.euler_quat());
        let b = if a.dot(b) < 0. { -b } else { b };
        let (z, y, x) = a.lerp(b, t).normalize().to_euler(EulerRot::ZYX);
        Vec3::new(x, y, z)
    }
}
