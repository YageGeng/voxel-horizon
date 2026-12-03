//! Read both shoulder views from the same fixed scene and verify the rendered aim point.

mod reticle;

pub(super) use reticle::ProjectedReticle;
use reticle::Sight;
use std::io;

use bevy::{
    ecs::system::SystemParam, input::mouse::AccumulatedMouseMotion, prelude::*,
};
use voxel_player::{
    Look, PhysicsPos, Player, PlayerCamera, PlayerView, ShoulderSide, Target,
};

use super::{Frame, Output};

/// Remembers the first shoulder's target until the scripted side switch settles.
#[derive(Default, Resource)]
pub(super) struct ShoulderTour {
    right_target: Option<(IVec3, Vec3)>,
}

/// Current gameplay, camera and HUD data read together after transform propagation and UI layout.
#[derive(SystemParam)]
pub(super) struct ShoulderScene<'w, 's> {
    view: Res<'w, PlayerView>,
    side: Res<'w, ShoulderSide>,
    target: Res<'w, Target>,
    camera: Query<
        'w,
        's,
        (
            &'static Camera,
            &'static Projection,
            &'static Transform,
            &'static GlobalTransform,
        ),
        With<PlayerCamera>,
    >,
    labels: Query<'w, 's, (&'static Text, &'static InheritedVisibility)>,
}

impl ShoulderScene<'_, '_> {
    /// Checks every step of the half-turn against the known wall, independently of gameplay collision.
    fn check_turn(&self, frame: u16) -> io::Result<()> {
        let (_, projection, lens, global) =
            self.camera.single().map_err(io::Error::other)?;
        let Projection::Perspective(perspective) = projection else {
            return Err(io::Error::other(
                "showcase requires a perspective camera",
            ));
        };
        let angle = (frame - 180) as f32 * std::f32::consts::PI / 30.;
        let expected = Vec3::new(angle.sin(), 0., angle.cos());
        if !global.forward().as_vec3().abs_diff_eq(expected, 0.002) {
            return Err(io::Error::other(format!(
                "camera did not follow the half-turn at frame {frame}"
            )));
        }

        let offset = lens.translation - Vec3::Y * Player::EYE_HEIGHT;
        let half_height = perspective.near * (perspective.fov * 0.5).tan();
        for x in [-1., 1.] {
            for y in [-1., 1.] {
                let corner = offset
                    + lens.rotation
                        * Vec3::new(
                            x * perspective.aspect_ratio * half_height,
                            y * half_height,
                            -perspective.near,
                        );
                // The wall faces the eye half a block ahead and spans three blocks horizontally.
                if corner.z >= 0.5 {
                    let crossing = corner * (0.5 / corner.z);
                    if crossing.x.abs() <= 1.5
                        && (0.0..2.0)
                            .contains(&(Player::EYE_HEIGHT + crossing.y))
                    {
                        return Err(io::Error::other(format!(
                            "near plane crosses the wall at frame {frame}, offset {crossing}"
                        )));
                    }
                }
            }
        }
        Ok(())
    }
}

impl ShoulderTour {
    const RIGHT: u16 = 66;
    const LEFT: u16 = 90;
    const BLOCKED: u16 = 120;
    const CLEARED: u16 = 150;
    const CLOSE: u16 = 178;
    const TURNED: u16 = 214;
    pub(super) const END: u16 = Self::TURNED + 1;
    pub(super) const SHOTS: [(u16, &'static str); 6] = [
        (Self::RIGHT, "right-shoulder.png"),
        (Self::LEFT, "left-shoulder.png"),
        (Self::BLOCKED, "shoulder-obstructed.png"),
        (Self::CLEARED, "shoulder-clear.png"),
        (Self::CLOSE, "shoulder-near-target.png"),
        (Self::TURNED, "shoulder-turned.png"),
    ];

    /// Moves to each fixed sight line and turns the real camera through 180 degrees using mouse input.
    pub(super) fn drive(
        frame: Res<'_, Frame>,
        mut keys: ResMut<'_, ButtonInput<KeyCode>>,
        mut motion: ResMut<'_, AccumulatedMouseMotion>,
        mut player: Single<'_, '_, (&mut PhysicsPos, &mut Look), With<Player>>,
    ) {
        match frame.0 {
            24 | 48 => keys.press(KeyCode::F5),
            25 | 49 => keys.release(KeyCode::F5),
            70 | 96 | 130 => keys.press(KeyCode::KeyU),
            71 | 97 | 131 => keys.release(KeyCode::KeyU),
            95 => {
                let (pos, look) = &mut *player;
                pos.curr.x -= 0.38;
                pos.prev = pos.curr;
                look.pitch = 0.;
            }
            156 => {
                let (pos, _) = &mut *player;
                pos.curr.x += 0.38;
                pos.curr.z += 2.;
                pos.prev = pos.curr;
            }
            181..=210 => {
                motion.delta.x =
                    -std::f32::consts::PI / (30. * Player::MOUSE_SENSITIVITY)
            }
            _ => {}
        }
    }

    /// Rejects a mirrored lens, a changed target or a capture taken before the camera settles.
    fn reticle(
        &mut self,
        frame: u16,
        scene: &ShoulderScene<'_, '_>,
    ) -> io::Result<Option<ProjectedReticle>> {
        let side = if matches!(frame, Self::RIGHT | Self::BLOCKED) {
            ShoulderSide::Right
        } else {
            ShoulderSide::Left
        };
        if *scene.view != PlayerView::Shoulder || *scene.side != side {
            return Err(io::Error::other(format!(
                "expected {side:?} shoulder, got {:?} {:?}",
                *scene.view, *scene.side
            )));
        }
        let label = match side {
            ShoulderSide::Right => "Right shoulder",
            ShoulderSide::Left => "Left shoulder",
        };
        if matches!(frame, Self::RIGHT | Self::LEFT)
            && !scene
                .labels
                .iter()
                .any(|(text, visible)| visible.get() && text.starts_with(label))
        {
            return Err(io::Error::other(format!(
                "missing visible {label} switch notice"
            )));
        }
        let (camera, _, lens, global) =
            scene.camera.single().map_err(io::Error::other)?;
        let local = lens.rotation.inverse()
            * (lens.translation - Vec3::Y * Player::EYE_HEIGHT);
        if frame == Self::TURNED {
            // Facing away from the wall puts it directly behind the avatar. The lens must retract.
            if global.forward().z > -0.99
                || !(0.1..0.6).contains(&local.length())
                || local.x >= 0.
            {
                return Err(io::Error::other(format!(
                    "180 degree turn failed at {local}, forward {}",
                    global.forward()
                )));
            }
            tracing::info!(
                "turned 180 degrees against the wall, camera clearance {:.3}",
                local.length()
            );
            return Ok(None);
        }
        let sign = if side == ShoulderSide::Right { 1. } else { -1. };
        if local.x * sign < 0.5 || local.z < 3. {
            return Err(io::Error::other(format!(
                "unsettled {side:?} lens at {local}"
            )));
        }
        let hit = scene
            .target
            .0
            .ok_or_else(|| io::Error::other("missing wall target"))?;
        if side == ShoulderSide::Right {
            self.right_target = Some((hit.cell, hit.point));
        } else if matches!(frame, Self::LEFT | Self::CLEARED)
            && !self.right_target.is_some_and(|(cell, point)| {
                hit.cell == cell && hit.point.distance_squared(point) < 1e-5
            })
        {
            return Err(io::Error::other(format!(
                "swapping shoulders shifted the hit from {:?} to {hit:?}",
                self.right_target
            )));
        }
        let projected = camera
            .world_to_viewport(global, hit.point)
            .map_err(io::Error::other)?;
        let size = camera
            .logical_viewport_size()
            .ok_or_else(|| io::Error::other("missing showcase viewport"))?;
        if (size.x * 0.5 - projected.x) * sign < 8. {
            return Err(io::Error::other(format!(
                "expected off-center {side:?} reticle, got {projected} in {size}"
            )));
        }
        let scale = camera
            .target_scaling_factor()
            .ok_or_else(|| io::Error::other("missing showcase scale"))?;
        tracing::info!(
            "capturing {side:?} shoulder at {local}, targeting {} at screen position {projected}",
            hit.cell
        );
        Ok(Some(ProjectedReticle {
            sight: match frame {
                Self::BLOCKED => Sight::Blocked,
                Self::CLOSE => Sight::ThroughAvatar,
                _ => Sight::Clear,
            },
            center: projected * scale,
            scale,
        }))
    }

    /// Validates the actual player state before issuing a GPU readback for a shoulder keyframe.
    pub(super) fn observe(
        mut tour: ResMut<'_, Self>,
        frame: Option<Res<'_, Frame>>,
        scene: ShoulderScene<'_, '_>,
        out: Res<'_, Output>,
        mut commands: Commands<'_, '_>,
        mut exit: MessageWriter<'_, AppExit>,
    ) {
        let Some(frame) = frame else {
            return;
        };
        if (181..=210).contains(&frame.0)
            && let Err(err) = scene.check_turn(frame.0)
        {
            tracing::error!("invalid shoulder turn: {err}");
            exit.write(AppExit::error());
            return;
        }
        if !Self::SHOTS.iter().any(|&(f, _)| f == frame.0) {
            return;
        }
        match tour.reticle(frame.0, &scene) {
            Ok(reticle) => out.request(&mut commands, frame.0, reticle),
            Err(err) => {
                tracing::error!(
                    "invalid shoulder showcase frame {}: {err}",
                    frame.0
                );
                exit.write(AppExit::error());
            }
        }
    }
}
