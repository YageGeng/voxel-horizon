//! How the avatar meets the view: the body stands under the eyes and turns to the yaw, chosen
//! joints share the view's pitch on top of the animated pose, and the head is hidden while the
//! camera looks out through the eyes. Both views see the same model.

use bevy::prelude::*;

use super::rig::{AvatarRoot, SkinMesh};
use crate::{CameraMode, Look, Player, PlayerView};

/// A joint's share of the view's pitch, from the shape file's `viewPitch`.
#[derive(Clone, Copy, Component, Debug)]
pub(super) struct PitchShare(pub f32);

impl Look {
    /// The avatar root's transform on the player's feet: turned to the yaw and set back so the
    /// model's `eye` (metres from the feet centre) sits on the vertical line the camera and the
    /// aim ray start from.
    pub(super) fn avatar_root(self, eye: Vec3) -> Transform {
        let yaw = Quat::from_rotation_y(self.yaw);
        Transform::from_translation(yaw * -eye.with_y(0.)).with_rotation(yaw)
    }
}

impl AvatarRoot {
    /// After animation, places each body under its player's eyes and adds the view's pitch to
    /// every joint that takes a share, on top of the animated pose the animation player
    /// rewrites every frame.
    pub(super) fn look(
        players: Query<'_, '_, &Look, With<Player>>,
        mut roots: Query<'_, '_, (&ChildOf, &Self, &mut Transform)>,
        mut joints: Query<'_, '_, (&PitchShare, &mut Transform), Without<Self>>,
    ) {
        for (parent, root, mut transform) in &mut roots {
            if let Ok(look) = players.get(parent.parent()) {
                transform.set_if_neq(look.avatar_root(root.eye));
            }
        }
        // There is one local player; its look pitches every share-taking joint.
        let Some(look) = players.iter().next() else {
            return;
        };
        for (share, mut transform) in &mut joints {
            transform.rotation *= Quat::from_rotation_x(look.pitch * share.0);
        }
    }
}

impl SkinMesh {
    /// Hides the parts marked hidden in first person (the neck, head and hair) while the
    /// camera looks out through the eyes, so the lens is never inside them; the rest of the
    /// body stays, exactly as the rear camera sees it.
    pub(super) fn follow_view(
        view: Res<'_, PlayerView>,
        mode: Res<'_, CameraMode>,
        mut meshes: Query<'_, '_, (&Self, &mut Visibility)>,
        added: Query<'_, '_, (), Added<Self>>,
    ) {
        if !(view.is_changed() || mode.is_changed() || !added.is_empty()) {
            return;
        }
        let through_eyes = view.through_eyes(*mode);
        for (mesh, mut visibility) in &mut meshes {
            visibility.set_if_neq(
                if through_eyes && mesh.hidden_in_first_person {
                    Visibility::Hidden
                } else {
                    Visibility::Inherited
                },
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::avatar::rig::AvatarAssets;
    use crate::avatar::tests::{rig_app, shipped, touching};

    /// The shipped body holding still, worn by a player looking `pitch` up, in `view`, with
    /// the view systems.
    fn app(view: PlayerView, pitch: f32) -> App {
        let mut shape = shipped();
        let roots = ["LowerTorso", "UpperTorso", "UpperArmR", "UpperArmL"];
        shape.animations = vec![touching("idle", &roots)];
        let mut app = rig_app(shape);
        app.insert_resource(view)
            .insert_resource(CameraMode::Player)
            .add_systems(
                Update,
                SkinMesh::follow_view.after(AvatarAssets::attach),
            )
            .add_systems(
                PostUpdate,
                AvatarRoot::look
                    .after(bevy::app::AnimationSystems)
                    .before(bevy::transform::TransformSystems::Propagate),
            );
        app.world_mut().spawn((
            Player,
            Look { yaw: 0.3, pitch },
            Transform::default(),
        ));
        app.update();
        app
    }

    /// The root turns to the yaw and sets the body back so its eyes sit over the feet centre.
    #[test]
    fn root_puts_the_eyes_over_the_feet() {
        let eye = Vec3::new(0., 1.62, -0.17);
        let root = Look {
            yaw: 1.1,
            pitch: 0.4,
        }
        .avatar_root(eye);
        let seen = root.transform_point(eye);
        assert!(seen.xz().abs_diff_eq(Vec2::ZERO, 1e-6), "{seen}");
        assert!((seen.y - eye.y).abs() < 1e-6);
    }

    /// The view's pitch is reapplied to the animated pose every frame, never on top of the
    /// previous frame's.
    #[test]
    fn view_pitch_does_not_accumulate() {
        let mut app = app(PlayerView::Rear, 0.6);
        let head = |app: &mut App| {
            let world = app.world_mut();
            let (_, transform) = world
                .query::<(&Name, &GlobalTransform)>()
                .iter(world)
                .find(|(name, _)| name.as_str() == "Head")
                .expect("head");
            *transform
        };
        app.update();
        let first = head(&mut app);
        for _ in 0..4 {
            app.update();
            assert!(
                head(&mut app)
                    .to_matrix()
                    .abs_diff_eq(first.to_matrix(), 1e-5)
            );
        }
    }

    /// First person hides only the head; the spectator camera and the rear view show it all.
    #[test]
    fn first_person_hides_only_the_head() {
        let mut app = app(PlayerView::First, 0.);
        let hidden = |app: &mut App, head: bool| {
            let world = app.world_mut();
            world
                .query::<(&SkinMesh, &Visibility)>()
                .iter(world)
                .filter(|(mesh, _)| mesh.hidden_in_first_person == head)
                .map(|(_, v)| *v == Visibility::Hidden)
                .collect::<Vec<_>>()
        };
        assert!(hidden(&mut app, true).iter().all(|&h| h), "head hidden");
        assert!(hidden(&mut app, false).iter().all(|&h| !h), "body shown");
        *app.world_mut().resource_mut::<CameraMode>() = CameraMode::Spectator;
        app.update();
        assert!(
            hidden(&mut app, true).iter().all(|&h| !h),
            "spectator sees the head"
        );
        *app.world_mut().resource_mut::<PlayerView>() = PlayerView::Rear;
        *app.world_mut().resource_mut::<CameraMode>() = CameraMode::Player;
        app.update();
        assert!(
            hidden(&mut app, true).iter().all(|&h| !h),
            "rear view sees the head"
        );
    }
}
