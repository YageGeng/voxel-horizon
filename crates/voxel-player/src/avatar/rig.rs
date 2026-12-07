//! The avatar skeleton: which joints exist, where each sits on its parent and what it draws.

use super::skin::SkinPart;
use bevy::prelude::*;

/// A body side, named from the avatar's point of view; its right is +X while it faces -Z.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Side {
    Right,
    Left,
}

impl Side {
    /// +1 on the right, -1 on the left, to mirror offsets and swing directions.
    pub(super) fn sign(self) -> f32 {
        match self {
            Self::Right => 1.,
            Self::Left => -1.,
        }
    }
}

/// Skeleton joints are also mesh origins, so animation requires no intermediate pivot entities.
#[derive(Clone, Copy, Component, Debug, Eq, PartialEq)]
pub(super) enum Joint {
    /// The feet, turned to the player's yaw.
    Root,
    /// The hip joints' centre; the trunk twists here while walking.
    Hips,
    /// The waist, carrying the chest and shoulders.
    Chest,
    Head,
    UpperArm(Side),
    /// Its joint is the elbow.
    Forearm(Side),
    /// Its joint is the wrist.
    Hand(Side),
    Thigh(Side),
    /// Its joint is the knee.
    Shin(Side),
    /// Its joint is the ankle.
    Foot(Side),
    /// The first-person forearm, parented to the camera instead of the body.
    ViewForearm,
    /// The first-person hand.
    ViewHand,
}

impl Joint {
    /// The joints hanging from this one, spawned as its children.
    pub(super) fn children(self) -> &'static [Self] {
        use Side::{Left, Right};
        match self {
            Self::Root => &[Self::Hips],
            Self::Hips => &[Self::Chest, Self::Thigh(Right), Self::Thigh(Left)],
            Self::Chest => {
                &[Self::Head, Self::UpperArm(Right), Self::UpperArm(Left)]
            }
            Self::UpperArm(Right) => &[Self::Forearm(Right)],
            Self::UpperArm(Left) => &[Self::Forearm(Left)],
            Self::Forearm(Right) => &[Self::Hand(Right)],
            Self::Forearm(Left) => &[Self::Hand(Left)],
            Self::Thigh(Right) => &[Self::Shin(Right)],
            Self::Thigh(Left) => &[Self::Shin(Left)],
            Self::Shin(Right) => &[Self::Foot(Right)],
            Self::Shin(Left) => &[Self::Foot(Left)],
            Self::ViewForearm => &[Self::ViewHand],
            Self::Head | Self::Hand(_) | Self::Foot(_) | Self::ViewHand => &[],
        }
    }

    /// The joint's rest position on its parent, in metres. The hips sit 32 texels up, so the
    /// legs reach the soles and the head's top is at 64.
    pub(super) fn anchor(self) -> Vec3 {
        let texels = match self {
            Self::Root | Self::ViewForearm => Vec3::ZERO,
            Self::Hips => Vec3::Y * 32.,
            Self::Chest => Vec3::Y * 6.,
            Self::Head => Vec3::Y * 17.,
            Self::UpperArm(side) => Vec3::new(8.5 * side.sign(), 16., 0.),
            Self::Forearm(_) => Vec3::Y * -11.,
            Self::Hand(_) | Self::ViewHand => Vec3::Y * -10.,
            Self::Thigh(side) => Vec3::new(2.5 * side.sign(), 0., 0.),
            Self::Shin(_) => Vec3::Y * -15.,
            Self::Foot(_) => Vec3::Y * -14.,
        };
        texels * SkinPart::TEXEL
    }

    /// The mesh drawn at this joint; the root only places the body.
    pub(super) fn part(self) -> Option<SkinPart> {
        Some(match self {
            Self::Root => return None,
            Self::Hips => SkinPart::Hips,
            Self::Chest => SkinPart::Chest,
            Self::Head => SkinPart::Head,
            Self::UpperArm(_) => SkinPart::UpperArm,
            Self::Forearm(_) | Self::ViewForearm => SkinPart::Forearm,
            Self::Hand(_) | Self::ViewHand => SkinPart::Hand,
            Self::Thigh(_) => SkinPart::Thigh,
            Self::Shin(_) => SkinPart::Shin,
            Self::Foot(_) => SkinPart::Foot,
        })
    }

    /// Whether the joint belongs to the first-person arm rather than the world body.
    pub(super) fn in_view(self) -> bool {
        matches!(self, Self::ViewForearm | Self::ViewHand)
    }
}
