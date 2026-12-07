//! Applies one shared stride and strike pose to the articulated avatar joints.
use super::motion::{Gait, HandSwing};
use super::rig::{Joint, Side};
use crate::{CameraMode, Look, OnGround, Player, PlayerCamera, PlayerView};
use bevy::{ecs::system::SystemParam, prelude::*};

/// Shoulder-pose weights shared by the world arm and the camera-local arm.
#[derive(Default)]
struct Stroke {
    windup: f32,
    contact: f32,
}

impl From<f32> for Stroke {
    /// Eases between rest, a raised fist, impact and rest across one swing period.
    fn from(phase: f32) -> Self {
        let ease = |t: f32| t * t * (3. - 2. * t);
        if phase < 0.25 {
            Self {
                windup: ease(phase / 0.25),
                contact: 0.,
            }
        } else if phase < 0.55 {
            let contact = ease((phase - 0.25) / 0.30);
            Self {
                windup: 1. - contact,
                contact,
            }
        } else {
            Self {
                windup: 0.,
                contact: 1. - ease((phase - 0.55) / 0.45),
            }
        }
    }
}

impl Stroke {
    /// Raises the upper arm high independently of aim, then extends it along the eye ray at
    /// impact.
    fn shoulder(&self, look_pitch: f32, rest: f32) -> Quat {
        let pitch = rest * (1. - self.windup - self.contact)
            + (2.3 + look_pitch * 0.30) * self.windup
            + (std::f32::consts::FRAC_PI_2 + look_pitch) * self.contact;
        Quat::from_rotation_y(self.windup * 0.28 + self.contact * 0.12)
            * Quat::from_rotation_x(pitch)
    }

    /// Folds the forearm back over the shoulder for the windup and nearly straightens it at
    /// impact, so the whole arm reaches along the eye ray.
    fn elbow(&self, rest: f32) -> Quat {
        Quat::from_rotation_x(
            rest * (1. - self.windup - self.contact)
                + 1.6 * self.windup
                + 0.1 * self.contact,
        )
    }

    /// Turns the tool in the fist: at rest it points back along the forearm like a carried
    /// tool, raised it trails behind the hand, and at impact its head leads the fist.
    fn wrist(&self) -> Quat {
        Quat::from_rotation_x(-2.8 * self.windup - 3.46 * self.contact)
    }

    /// Frames the same windup and contact in the lower right of the first-person lens.
    fn view_arm(&self, idle: f32) -> (Vec3, Quat) {
        let thrust = self.contact - self.windup * 0.45;
        let offset = Vec3::new(
            0.112 - thrust * 0.017,
            -0.099 + self.windup * 0.015 + idle * 0.035,
            -0.085 - thrust * 0.024,
        );
        let rotation = Quat::from_rotation_y(0.22 + thrust * 0.14)
            * Quat::from_rotation_x(
                1.82 + idle + 0.22 * self.windup - 0.12 * self.contact,
            );
        (offset, rotation)
    }
}

type FeetPose<'a> = (&'a Look, &'a OnGround, &'a Transform);

/// One frame's animation inputs, shared by every joint.
struct Pose {
    look: Look,
    /// The stride's leg swing (x) and swing rate (y), both faded out at rest.
    stride: Vec2,
    idle: f32,
    stroke: Stroke,
}

impl Pose {
    /// How far the knee on `side` bends back; only the leg swinging forward lifts its foot.
    fn knee(&self, side: Side) -> f32 {
        (side.sign() * self.stride.y).max(0.) * 1.1
    }

    /// The joint's rotation on its parent. Arms swing against the leg on the same side.
    fn rotation(&self, joint: Joint) -> Quat {
        let swing = self.stride.x;
        match joint {
            Joint::Root => Quat::from_rotation_y(self.look.yaw),
            // The trunk twists with the stride; the head cancels the twist to keep looking ahead.
            Joint::Hips => Quat::from_rotation_y(swing * 0.12),
            Joint::Chest => Quat::from_rotation_y(-swing * 0.2),
            Joint::Head => {
                Quat::from_rotation_y(swing * 0.08)
                    * Quat::from_rotation_x(self.look.pitch)
            }
            Joint::Hand(Side::Left) | Joint::ViewHand => Quat::IDENTITY,
            Joint::Hand(Side::Right) => self.stroke.wrist(),
            Joint::Thigh(side) => {
                Quat::from_rotation_x(side.sign() * swing * 0.75)
            }
            Joint::Shin(side) => Quat::from_rotation_x(-self.knee(side)),
            // Keeps most of the sole parallel to the ground through the stride.
            Joint::Foot(side) => Quat::from_rotation_x(
                (self.knee(side) - side.sign() * swing * 0.75) * 0.8,
            ),
            Joint::UpperArm(Side::Left) => {
                Quat::from_rotation_z(-0.06)
                    * Quat::from_rotation_x(swing * 0.7 + self.idle)
            }
            Joint::Forearm(Side::Left) => {
                Quat::from_rotation_x(0.3 + swing.max(0.) * 0.4)
            }
            Joint::UpperArm(Side::Right) => self
                .stroke
                .shoulder(self.look.pitch, -swing * 0.7 - self.idle),
            // The holding arm keeps its forearm raised toward the front.
            Joint::Forearm(Side::Right) => self.stroke.elbow(0.45),
            // Placed with its translation by `animate`, which also needs the offset.
            Joint::ViewForearm => Quat::IDENTITY,
        }
    }
}

/// Read-only snapshot of the controlled body and its rendering lens.
#[derive(SystemParam)]
pub(super) struct PoseInput<'w, 's> {
    time: Res<'w, Time<Virtual>>,
    swing: Res<'w, HandSwing>,
    view: Res<'w, PlayerView>,
    mode: Res<'w, CameraMode>,
    player: Single<'w, 's, FeetPose<'static>, (With<Player>, Without<Joint>)>,
    camera: Single<
        'w,
        's,
        &'static Transform,
        (With<PlayerCamera>, Without<Joint>),
    >,
}

impl PoseInput<'_, '_> {
    /// Applies a stroke only to the right arm and keeps the distance-driven leg cycle independent.
    pub(super) fn animate(
        input: PoseInput<'_, '_>,
        mut joints: Query<'_, '_, (&Joint, &mut Transform, &mut Visibility)>,
        mut gait: Local<'_, Gait>,
    ) {
        let (look, ground, feet) = *input.player;
        let first = *input.mode == CameraMode::Player
            && *input.view == PlayerView::First;
        // In a confined space the back of the head would fill the crosshair and hide the target.
        let body = *input.mode == CameraMode::Spectator
            || (!first
                && input
                    .camera
                    .translation
                    .distance_squared(Vec3::Y * Player::EYE_HEIGHT)
                    > 1.5_f32.powi(2));
        let pose = Pose {
            look: *look,
            stride: gait.advance(
                feet.translation,
                ground.0,
                input.time.delta_secs(),
            ),
            idle: (input.time.elapsed_secs() * 2.).sin() * 0.025,
            stroke: input
                .swing
                .phase(input.time.elapsed())
                .map(Stroke::from)
                .unwrap_or_default(),
        };
        for (&joint, mut transform, mut visibility) in &mut joints {
            if matches!(joint, Joint::Root | Joint::ViewForearm) {
                let visible = if joint == Joint::Root { body } else { first };
                visibility.set_if_neq(if visible {
                    Visibility::Inherited
                } else {
                    Visibility::Hidden
                });
            }
            if !(if joint.in_view() { first } else { body }) {
                continue;
            }
            let rotation = if joint == Joint::ViewForearm {
                let (offset, rotation) = pose.stroke.view_arm(pose.idle);
                transform
                    .reborrow()
                    .map_unchanged(|t| &mut t.translation)
                    .set_if_neq(offset);
                rotation
            } else {
                pose.rotation(joint)
            };
            transform
                .map_unchanged(|t| &mut t.rotation)
                .set_if_neq(rotation);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::RightHandGrip;
    use std::{
        f32::consts::{FRAC_PI_2, TAU},
        time::Duration,
    };

    /// Runs the production animation on visible joints without starting a renderer.
    fn rig(pitch: f32) -> App {
        let mut app = App::new();
        app.init_resource::<Time<Virtual>>()
            .init_resource::<HandSwing>()
            .init_resource::<CameraMode>()
            .insert_resource(PlayerView::Rear)
            .add_systems(Update, PoseInput::animate);
        app.world_mut().spawn((
            Player,
            Look { yaw: 0., pitch },
            Transform::default(),
        ));
        app.world_mut().spawn((
            PlayerCamera,
            Transform::from_xyz(0., Player::EYE_HEIGHT, 4.5),
        ));
        app
    }

    /// The hand lifts before hitting a floor block, and can reach in all three cardinal pitches.
    #[test]
    fn grip_winds_up_then_reaches_the_aim_direction() {
        let (shoulder, elbow, wrist) = (
            Joint::UpperArm(Side::Right),
            Joint::Forearm(Side::Right),
            Joint::Hand(Side::Right),
        );
        for pitch in [-FRAC_PI_2, 0., FRAC_PI_2] {
            let mut app = rig(pitch);
            let [upper, fore, hand] = [shoulder, elbow, wrist].map(|joint| {
                app.world_mut()
                    .spawn((joint, Transform::default(), Visibility::Inherited))
                    .id()
            });
            app.world_mut()
                .resource_mut::<HandSwing>()
                .strike(Duration::ZERO, true);
            // The grip relative to the shoulder, through the elbow and the turning wrist.
            let mut grip = |millis| {
                app.world_mut()
                    .resource_mut::<Time<Virtual>>()
                    .advance_by(Duration::from_millis(millis));
                app.update();
                let rotation =
                    |id| app.world().get::<Transform>(id).unwrap().rotation;
                rotation(upper)
                    * (elbow.anchor()
                        + rotation(fore)
                            * (wrist.anchor()
                                + rotation(hand) * RightHandGrip::OFFSET))
            };
            let rest = grip(0);
            let lifted = grip(75);
            let contact = grip(90);
            let settled = grip(135);
            assert!(
                lifted.distance(rest).max(contact.distance(rest)) > 0.35,
                "{pitch}: {lifted:?}, {contact:?}"
            );
            // The windup holds the grip above the shoulder, whatever the aim.
            assert!(lifted.y > 0.3, "{pitch}: {lifted:?}");
            if pitch < 0. {
                assert!(
                    lifted.y - contact.y > 0.17,
                    "{lifted:?} -> {contact:?}"
                );
            }
            let aim = Quat::from_rotation_x(pitch) * Vec3::NEG_Z;
            assert!(
                contact.normalize().dot(aim) > 0.95,
                "{pitch}: {contact:?}"
            );
            assert!(settled.distance(rest) < 0.025);
        }
    }

    /// A walking knee only ever bends backward, and only on the leg swinging forward.
    #[test]
    fn knees_bend_back_on_the_forward_leg() {
        for cycle in 0..16 {
            let (sin, cos) = (cycle as f32 * TAU / 16.).sin_cos();
            let pose = Pose {
                look: Look::default(),
                stride: Vec2::new(sin, cos),
                idle: 0.,
                stroke: Stroke::default(),
            };
            for side in [Side::Right, Side::Left] {
                let shin = pose.rotation(Joint::Shin(side)) * Vec3::NEG_Y;
                assert!(shin.z > -1e-6, "{cycle} {side:?}: {shin:?}");
                if side.sign() * cos > 0.5 {
                    assert!(
                        shin.z > 0.3,
                        "{cycle} {side:?} does not lift: {shin:?}"
                    );
                } else if side.sign() * cos < 0. {
                    assert!(
                        shin.z.abs() < 1e-6,
                        "{cycle} {side:?} bends while planted"
                    );
                }
            }
        }
    }

    /// Idle breathing animates the arms without invalidating the trunk, head or legs.
    #[test]
    fn stationary_joints_keep_their_transform_ticks() {
        let mut app = rig(0.2);
        let still = [
            Joint::Root,
            Joint::Hips,
            Joint::Chest,
            Joint::Head,
            Joint::Thigh(Side::Left),
            Joint::Shin(Side::Right),
            Joint::Foot(Side::Left),
        ];
        let ids =
            still
                .iter()
                .chain(&[Joint::UpperArm(Side::Left)])
                .map(|&joint| {
                    app.world_mut()
                        .spawn((
                            joint,
                            Transform::default(),
                            Visibility::Inherited,
                        ))
                        .id()
                });
        let ids: Vec<_> = ids.collect();
        app.update();
        let ticks = |app: &App| -> Vec<_> {
            ids.iter()
                .map(|&id| {
                    app.world()
                        .entity(id)
                        .get_ref::<Transform>()
                        .unwrap()
                        .last_changed()
                })
                .collect()
        };
        let before = ticks(&app);
        app.world_mut()
            .resource_mut::<Time<Virtual>>()
            .advance_by(Duration::from_millis(16));
        app.update();
        let after = ticks(&app);
        assert_eq!(before[..still.len()], after[..still.len()]);
        assert_ne!(before[still.len()], after[still.len()]);
    }
}
