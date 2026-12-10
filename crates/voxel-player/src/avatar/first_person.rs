//! First person: the body is hidden so it never blocks the view, and the pack's arm model
//! (`arm.json`) hangs from the camera, placed as Minecraft places its first-person arm and
//! adapted to YSM's model space as YSM does.

use std::f32::consts::PI;

use bevy::prelude::*;
use typed_builder::TypedBuilder;
use voxel_inventory::Item;

use super::context::AvatarContext;
use super::rig::{AvatarRoot, Bone, SkeletonExt};
use super::{Hand, KnapArms};

/// Seconds a newly held item takes to rise into view.
const EQUIP: f32 = 0.15;

/// How far both arms rise above Minecraft's empty-hand pose, in blocks, so the fist shows
/// under the item it holds.
const ARM_LIFT: f32 = 0.12;

/// How far a knapping hand moves toward the middle of the view, in blocks.
const KNAP_INWARD: f32 = 0.18;

/// How far the knapping hammer hand lifts at the top of a blow, in blocks.
const KNAP_LIFT: f32 = 0.12;

/// The pack's first-person arms under the player camera.
#[derive(Component, TypedBuilder)]
pub(super) struct FirstPersonArms {
    /// Arm bone entities by skeleton index.
    pub bones: Vec<Entity>,
    /// The right arm's root bone.
    #[builder(default)]
    pub right: Option<u16>,
    /// The left arm's root bone.
    #[builder(default)]
    pub left: Option<u16>,
    /// Each hand's equip motion (main, off).
    #[builder(default)]
    pub equip: [Equip; 2],
}

/// A hand lowering and rising again when what it holds changes, as in Minecraft.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Equip {
    /// What the hand held last frame.
    held: Option<Item>,
    /// How far the hand is still lowered, from 1 to 0.
    lowered: f32,
}

impl Equip {
    /// Advances by `dt` seconds with the hand now holding `item`; returns how far it is
    /// lowered.
    fn update(&mut self, item: Option<Item>, dt: f32) -> f32 {
        if self.held != item {
            self.held = item;
            self.lowered = 1.;
        }
        self.lowered = (self.lowered - dt / EQUIP).max(0.);
        self.lowered
    }
}

impl Hand {
    /// +1 for the right (main) hand, -1 for the left.
    fn side(self) -> f32 {
        match self {
            Self::Main => 1.,
            Self::Off => -1.,
        }
    }

    /// Where Minecraft holds this hand's first-person arm in view space, `swing` through a
    /// swing and lowered by `equip` (1 fully lowered), followed by YSM's step from Minecraft's
    /// arm space into its own model space (a half turn about Z and a shift to the shoulder).
    pub(super) fn arm_in_view(self, swing: Option<f32>, equip: f32) -> Mat4 {
        let f = self.side();
        let p = swing.unwrap_or(0.);
        let s = p.sqrt();
        let degrees = |d: f32| d.to_radians();
        Mat4::from_translation(Vec3::new(
            f * (-0.3 * (s * PI).sin() + 0.64),
            0.4 * (s * 2. * PI).sin() - 0.6 - 0.6 * equip,
            -0.4 * (p * PI).sin() - 0.72,
        )) * Mat4::from_rotation_y(degrees(f * 45.))
            * Mat4::from_rotation_y(degrees(f * 70. * (s * PI).sin()))
            * Mat4::from_rotation_z(degrees(f * -20. * (p * p * PI).sin()))
            * Mat4::from_translation(Vec3::new(-f, 3.6, 3.5))
            * Mat4::from_rotation_z(degrees(f * 120.))
            * Mat4::from_rotation_x(degrees(200.))
            * Mat4::from_rotation_y(degrees(f * -135.))
            * Mat4::from_translation(Vec3::new(f * 5.6, 0., 0.))
            * Mat4::from_translation(Vec3::new(-f * 0.25, 1.8, 0.))
            * Mat4::from_rotation_z(PI)
    }
}

impl Hand {
    /// The transform of this hand's arm root under the first-person holder: its view
    /// placement (`arm_in_view` moved by `offset`) followed by the bone's own pose `local`.
    /// The placement has unit scale, so it decomposes safely; composing `local` afterwards
    /// keeps a pack's zero scale from turning the rotation into NaN.
    pub(super) fn arm_transform(
        self,
        swing: Option<f32>,
        equip: f32,
        offset: Vec3,
        local: Transform,
    ) -> Transform {
        Transform::from_matrix(
            Mat4::from_translation(offset) * self.arm_in_view(swing, equip),
        )
        .mul_transform(local)
    }
}

impl KnapArms {
    /// The view-space offset of `hand` while knapping: both hands toward the middle, the
    /// hammer hand lifting and coming down through a blow.
    fn offset(self, hand: Hand) -> Vec3 {
        let inward = Vec3::X * -hand.side() * KNAP_INWARD;
        let lift = match (self, hand) {
            (Self::Blow { phase }, Hand::Main) => {
                // Up through the first 40%, then down onto the stone.
                let up = if phase < 0.4 {
                    phase / 0.4
                } else {
                    (1. - phase) / 0.6
                };
                Vec3::Y * KNAP_LIFT * up
            },
            _ => Vec3::ZERO,
        };
        inward + lift
    }
}

impl FirstPersonArms {
    /// Shows the arms and hides the body while the camera looks through the eyes, and the
    /// reverse otherwise; then poses the arms.
    pub(super) fn follow(
        context: AvatarContext<'_>,
        mut bodies: Query<
            '_,
            '_,
            (&AvatarRoot, &mut Visibility),
            Without<Self>,
        >,
        mut arms: Query<
            '_,
            '_,
            (&mut Self, &mut Visibility),
            Without<AvatarRoot>,
        >,
        mut bones: Query<'_, '_, &mut Transform, With<Bone>>,
    ) {
        let through_eyes = context.through_eyes();
        let (shown, hidden) = (Visibility::Inherited, Visibility::Hidden);
        let Some((root, mut body)) = bodies.iter_mut().next() else {
            return;
        };
        body.set_if_neq(if through_eyes { hidden } else { shown });
        for (mut arms, mut visibility) in &mut arms {
            visibility.set_if_neq(if through_eyes { shown } else { hidden });
            if through_eyes {
                arms.pose(&context, root, &mut bones);
            }
        }
    }

    /// Poses the arm bones: the pack's first-person animation on every bone, and
    /// Minecraft's placement, swing and equip on the two arm roots. The left arm shows only
    /// while the off hand holds something or knapping takes it.
    fn pose(
        &mut self,
        context: &AvatarContext<'_>,
        root: &AvatarRoot,
        bones: &mut Query<'_, '_, &mut Transform, With<Bone>>,
    ) {
        let (Some(arm), Some(pose)) =
            (root.pack.arm.as_ref(), root.animator.arm_pose())
        else {
            return;
        };
        let dt = context.dt();
        let knap = context.knap();
        let [main_item, off_item] = context.items();
        let [main_equip, off_equip] = &mut self.equip;
        let main_lowered = main_equip.update(main_item, dt);
        let off_lowered = off_equip.update(off_item, dt);
        let left_shown = off_item.is_some() || knap.is_some();
        for (index, &entity) in (0u16..).zip(&self.bones) {
            let Ok(mut transform) = bones.get_mut(entity) else {
                continue;
            };
            let local = arm.skeleton.bone_transform(pose, index);
            let (hand, lowered) = if Some(index) == self.right {
                (Hand::Main, main_lowered)
            } else if Some(index) == self.left {
                (Hand::Off, off_lowered)
            } else {
                transform.set_if_neq(local);
                continue;
            };
            if hand == Hand::Off && !left_shown {
                transform.set_if_neq(local.with_scale(Vec3::ZERO));
                continue;
            }
            let offset = Vec3::Y * ARM_LIFT
                + knap.map_or(Vec3::ZERO, |knap| knap.offset(hand));
            transform.set_if_neq(hand.arm_transform(
                context.stroke(hand),
                lowered,
                offset,
                local,
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::avatar::tests::{rig_app, spawn_player};
    use crate::{CameraMode, Look, PlayerView};

    /// The end of a swing puts the arm back where it rests.
    #[test]
    fn swing_arc_returns_home() {
        let rest = Hand::Main.arm_in_view(None, 0.);
        assert!(Hand::Main.arm_in_view(Some(0.), 0.).abs_diff_eq(rest, 1e-5));
        assert!(Hand::Main.arm_in_view(Some(1.), 0.).abs_diff_eq(rest, 1e-4));
        assert!(
            !Hand::Main
                .arm_in_view(Some(0.5), 0.)
                .abs_diff_eq(rest, 1e-2)
        );
    }

    /// An arm root a pack scales to nothing stays finite instead of turning NaN.
    #[test]
    fn zero_scaled_arm_stays_finite() {
        let arm = Hand::Main.arm_transform(
            None,
            0.,
            Vec3::ZERO,
            Transform::from_xyz(0.1, 1.8, 0.).with_scale(Vec3::ZERO),
        );
        assert!(
            arm.translation.is_finite() && arm.rotation.is_finite(),
            "{arm:?}"
        );
        assert_eq!(arm.scale, Vec3::ZERO);
    }

    /// The left arm is the right arm mirrored across the view's middle.
    #[test]
    fn off_hand_mirrors_the_main_hand() {
        let right = Hand::Main.arm_in_view(None, 0.).w_axis;
        let left = Hand::Off.arm_in_view(None, 0.).w_axis;
        assert!((right.x + left.x).abs() < 1e-4, "{right} {left}");
        assert!(
            (right.y - left.y).abs() < 1e-4 && (right.z - left.z).abs() < 1e-4
        );
        assert!(
            right.x > 0. && right.z < 0.,
            "the right arm is ahead and to the right"
        );
    }

    /// The visibility of the body and of the first-person arms.
    fn shown(app: &mut App) -> (Visibility, Visibility) {
        let world = app.world_mut();
        let body = *world
            .query_filtered::<&Visibility, With<AvatarRoot>>()
            .single(world)
            .expect("body");
        let arms = *world
            .query_filtered::<&Visibility, With<FirstPersonArms>>()
            .single(world)
            .expect("arms");
        (body, arms)
    }

    /// First person shows the arms and not the body; the rear view the reverse, both ways.
    #[test]
    fn views_swap_the_visible_model() {
        let mut app = rig_app();
        spawn_player(&mut app, Look::default());
        let (hidden, shown_) = (Visibility::Hidden, Visibility::Inherited);
        for (view, expected) in [
            (PlayerView::First, (hidden, shown_)),
            (PlayerView::Rear, (shown_, hidden)),
            (PlayerView::First, (hidden, shown_)),
        ] {
            app.insert_resource(view);
            app.update();
            assert_eq!(shown(&mut app), expected, "{view:?}");
        }
        app.insert_resource(CameraMode::Spectator);
        app.update();
        assert_eq!(shown(&mut app), (shown_, hidden));
    }

    /// The hidden body keeps animating, so the rear view never jumps.
    #[test]
    fn main_model_keeps_animating_in_first_person() {
        let mut app = rig_app();
        app.insert_resource(PlayerView::First);
        spawn_player(
            &mut app,
            Look {
                yaw: 0.,
                pitch: 0.5,
            },
        );
        for _ in 0..10 {
            app.update();
        }
        let world = app.world_mut();
        let root = world.query::<&AvatarRoot>().single(world).expect("body");
        let head = root.pack.main.skeleton.find("Head").expect("head");
        assert!(root.animator.pose().bone(head).rotation.x > 0.4);
    }

    /// The left arm shows only while the off hand holds something or knapping takes it.
    #[test]
    fn left_arm_shows_only_with_an_off_hand_item() {
        let mut app = rig_app();
        app.insert_resource(PlayerView::First);
        spawn_player(&mut app, Look::default());
        let left_scale = |app: &mut App| {
            let world = app.world_mut();
            let (arms,) = world
                .query::<(&FirstPersonArms,)>()
                .single(world)
                .expect("arms");
            let entity = arms
                .left
                .and_then(|left| arms.bones.get(usize::from(left)).copied())
                .expect("left arm");
            world.get::<Transform>(entity).expect("posed").scale
        };
        app.update();
        app.update();
        assert_eq!(left_scale(&mut app), Vec3::ZERO);
        app.insert_resource(crate::avatar::ArmsOverride(Some(KnapArms::Ready)));
        app.update();
        assert!(left_scale(&mut app).length() > 0.5);
    }
}
