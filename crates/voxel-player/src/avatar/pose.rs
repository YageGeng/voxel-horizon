//! Applies one shared stride and strike pose to the rigid avatar joints.
use super::motion::{Gait, HandSwing};
use crate::{CameraMode, Look, OnGround, Player, PlayerCamera, PlayerView};
use bevy::{ecs::system::SystemParam, prelude::*};

/// Skeleton joints are also mesh origins, so animation requires no intermediate pivot entities.
#[derive(Clone, Copy, Component, PartialEq, Eq)]
pub(super) enum Joint {
    Root,
    Head,
    Torso,
    ArmRight,
    ArmLeft,
    LegRight,
    LegLeft,
    HandView,
}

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
    /// Lifts the fist independently of aim, then extends it along the eye ray at impact.
    fn shoulder(&self, look_pitch: f32, rest: f32) -> Quat {
        let pitch = rest * (1. - self.windup - self.contact)
            + (1.55 + look_pitch * 0.30) * self.windup
            + (std::f32::consts::FRAC_PI_2 + look_pitch) * self.contact;
        Quat::from_rotation_y(self.windup * 0.28 + self.contact * 0.12)
            * Quat::from_rotation_x(pitch)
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
        let step =
            gait.advance(feet.translation, ground.0, input.time.delta_secs());
        let idle = (input.time.elapsed_secs() * 2.).sin() * 0.025;
        let stroke = input
            .swing
            .phase(input.time.elapsed())
            .map(Stroke::from)
            .unwrap_or_default();
        for (joint, mut transform, mut visibility) in &mut joints {
            if matches!(joint, Joint::Root | Joint::HandView) {
                let visible = if *joint == Joint::Root { body } else { first };
                visibility.set_if_neq(if visible {
                    Visibility::Inherited
                } else {
                    Visibility::Hidden
                });
            }
            if (*joint == Joint::HandView && !first)
                || (*joint != Joint::HandView && !body)
            {
                continue;
            }
            let rotation = match joint {
                Joint::Root => Quat::from_rotation_y(look.yaw),
                Joint::Head => Quat::from_rotation_x(look.pitch),
                Joint::Torso => continue,
                Joint::LegRight => Quat::from_rotation_x(step * 0.85),
                Joint::LegLeft => Quat::from_rotation_x(-step * 0.85),
                Joint::ArmLeft => Quat::from_rotation_x(step * 0.7 + idle),
                Joint::ArmRight => {
                    stroke.shoulder(look.pitch, -step * 0.7 - idle)
                }
                Joint::HandView => {
                    let (offset, rotation) = stroke.view_arm(idle);
                    transform
                        .reborrow()
                        .map_unchanged(|t| &mut t.translation)
                        .set_if_neq(offset);
                    rotation
                }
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
    use std::{f32::consts::FRAC_PI_2, time::Duration};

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
        for pitch in [-FRAC_PI_2, 0., FRAC_PI_2] {
            let mut app = rig(pitch);
            let arm = app
                .world_mut()
                .spawn((
                    Joint::ArmRight,
                    Transform::default(),
                    Visibility::Inherited,
                ))
                .id();
            app.world_mut()
                .resource_mut::<HandSwing>()
                .strike(Duration::ZERO, true);
            let mut grip = |millis| {
                app.world_mut()
                    .resource_mut::<Time<Virtual>>()
                    .advance_by(Duration::from_millis(millis));
                app.update();
                app.world().get::<Transform>(arm).unwrap().rotation
                    * (Vec3::NEG_Y * 0.5625)
            };
            let rest = grip(0);
            let lifted = grip(75);
            let contact = grip(90);
            let settled = grip(135);
            assert!(
                lifted.distance(rest).max(contact.distance(rest)) > 0.35,
                "{pitch}: {lifted:?}, {contact:?}"
            );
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

    /// Idle breathing animates the arms without invalidating the root, head or legs.
    #[test]
    fn stationary_joints_keep_their_transform_ticks() {
        let mut app = rig(0.2);
        let ids = [
            Joint::Root,
            Joint::Head,
            Joint::LegLeft,
            Joint::LegRight,
            Joint::ArmLeft,
        ]
        .map(|joint| {
            app.world_mut()
                .spawn((joint, Transform::default(), Visibility::Inherited))
                .id()
        });
        app.update();
        let ticks = |app: &App| {
            ids.map(|id| {
                app.world()
                    .entity(id)
                    .get_ref::<Transform>()
                    .unwrap()
                    .last_changed()
            })
        };
        let before = ticks(&app);
        app.world_mut()
            .resource_mut::<Time<Virtual>>()
            .advance_by(Duration::from_millis(16));
        app.update();
        let after = ticks(&app);
        assert_eq!(before[..4], after[..4]);
        assert_ne!(before[4], after[4]);
    }
}
