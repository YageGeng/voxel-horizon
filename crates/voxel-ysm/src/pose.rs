//! A skeleton's pose: each bone's offset from its rest pose, and the local transform that
//! offset gives.

use glam::{Quat, Vec3};

use crate::frame::YsmFrame;
use crate::geometry::Skeleton;

/// One bone's offset from its rest pose, in YSM's frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BonePose {
    /// Radians added to the rest rotation (applied X then Y then Z).
    pub rotation: Vec3,
    /// Blocks added to the bone's position.
    pub position: Vec3,
    /// Scale factor per axis.
    pub scale: Vec3,
}

impl Default for BonePose {
    /// The rest pose: no offset.
    fn default() -> Self {
        Self {
            rotation: Vec3::ZERO,
            position: Vec3::ZERO,
            scale: Vec3::ONE,
        }
    }
}

/// Every bone's offset, indexed like the skeleton.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Pose(pub(crate) Vec<BonePose>);

impl Pose {
    /// The rest pose of `bones` bones.
    #[must_use]
    pub fn rest(bones: usize) -> Self {
        Self(vec![BonePose::default(); bones])
    }

    /// Puts all `bones` bones back at rest, reusing the storage.
    pub(crate) fn reset(&mut self, bones: usize) {
        self.0.clear();
        self.0.resize(bones, BonePose::default());
    }

    /// The offset of `bone`; bones out of range are at rest.
    #[must_use]
    pub fn bone(&self, bone: u16) -> BonePose {
        self.0.get(usize::from(bone)).copied().unwrap_or_default()
    }

    /// The local transform of `bone` relative to its parent: translation from the parent's
    /// pivot to its own plus the position offset, the rest rotation plus the offset
    /// (X then Y then Z), and the scale.
    #[must_use]
    pub fn local(&self, skeleton: &Skeleton, bone: u16) -> (Vec3, Quat, Vec3) {
        let Some(rest) = skeleton.bones.get(usize::from(bone)) else {
            return (Vec3::ZERO, Quat::IDENTITY, Vec3::ONE);
        };
        let parent_pivot = rest
            .parent
            .and_then(|parent| skeleton.bones.get(usize::from(parent)))
            .map_or(Vec3::ZERO, |parent| parent.pivot);
        let offset = self.bone(bone);
        (
            rest.pivot - parent_pivot + offset.position,
            (rest.rotation + offset.rotation).euler_quat(),
            offset.scale,
        )
    }
}
