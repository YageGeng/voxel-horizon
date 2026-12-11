//! The avatar's bones: one entity per bone under a root on the player's feet, skinned by one
//! mesh, posed every frame by the pack's controllers.

use std::f32::consts::FRAC_1_SQRT_2;
use std::sync::Arc;

use bevy::camera::visibility::NoFrustumCulling;
use bevy::mesh::skinning::SkinnedMesh;
use bevy::prelude::*;
use voxel_ui::AvatarSettings;
use voxel_ysm::controller::{Animator, FrameInput};
use voxel_ysm::geometry::Skeleton;
use voxel_ysm::pack::Pack;
use voxel_ysm::pose::Pose;

use super::assets::{AvatarRig, SkinnedModel};
use super::context::{AvatarContext, BodyYaw, HandParts, PlayerParts};
use super::first_person::FirstPersonArms;
use super::state::HeldHands;
use super::{AvatarOwner, ExtraLock, HandGrip, LocalAvatar};
use voxel_player::{Hand, LocalPlayer, Player};

/// Records the model and resolved texture currently worn by a player.
#[derive(Component)]
pub(super) struct HasAvatar {
    /// The actual rig, which can be the built-in fallback while another model loads.
    pub model: String,
    /// The texture name passed to the animator and used by the skinned meshes.
    pub texture: String,
}

/// A bone entity, which [`AvatarRoot::animate`] or the first-person arms pose.
#[derive(Clone, Copy, Component, Debug, Default)]
pub(super) struct Bone;

/// The player state, hand state and animation lock sampled for each avatar.
type AnimationPlayer = (
    PlayerParts,
    HandParts<'static>,
    Has<LocalPlayer>,
    Option<&'static ExtraLock>,
);

/// Replicated state sampled from the wearer when its model attaches or changes.
type RemoteWearer = (
    &'static HasAvatar,
    Option<Ref<'static, super::RemoteAvatarClip>>,
    Option<Ref<'static, super::AvatarConfigValues>>,
);

/// Values to restore when a later public snapshot drops an override on this rig.
#[derive(Component, Default)]
pub(super) struct ConfigDefaults(std::collections::HashMap<String, f32>);

/// The avatar's root on the player's feet: it turns with the body and scales the model.
#[derive(Component)]
#[require(ConfigDefaults)]
pub struct AvatarRoot {
    /// The pack.
    pub(crate) pack: Arc<Pack>,
    /// The controllers and poses.
    pub(crate) animator: Animator,
    /// Bone entities by skeleton index.
    pub(crate) bones: Vec<Entity>,
}

impl AvatarRoot {
    /// The model worn.
    #[must_use]
    pub fn pack(&self) -> &Arc<Pack> {
        &self.pack
    }

    /// The model's controllers.
    #[must_use]
    pub fn animator(&self) -> &Animator {
        &self.animator
    }

    /// The model's controllers, to play extra animations and set variables.
    pub fn animator_mut(&mut self) -> &mut Animator {
        &mut self.animator
    }
}

/// Where YSM puts a held item relative to its hand locator: 1/16 down, 0.1 forward, and
/// turned -90° about X so the item's display pose reads as in a Minecraft hand.
pub(super) const LOCATOR_ITEM: Transform = Transform {
    translation: Vec3::new(0., -1. / 16., -0.1),
    rotation: Quat::from_xyzw(-FRAC_1_SQRT_2, 0., 0., FRAC_1_SQRT_2),
    scale: Vec3::ONE,
};

/// The avatar's view of a pack skeleton: Bevy transforms of its pose, and its bones as
/// entities.
pub(super) trait SkeletonExt {
    /// `pose`'s local transform of `bone` as a Bevy transform.
    fn bone_transform(&self, pose: &Pose, bone: u16) -> Transform;

    /// Finds the hand's locator or hand joint, accepting exporter-appended numeric suffixes
    /// and optionally restricting the search to joints under `subtree`.
    fn find_hand_joint(&self, hand: Hand, subtree: Option<u16>) -> Option<u16>;

    /// The bone `hand`'s grip hangs from: its locator, else the hand, else the arm.
    fn grip(&self, hand: Hand) -> Option<u16>;

    /// Walks from a joint through its authored parents, including the joint itself.
    fn ancestors(&self, bone: u16) -> impl Iterator<Item = u16>;

    /// Composes a posed joint into the frame of an exclusive ancestor, or model space.
    fn relative_pose(
        &self,
        pose: &Pose,
        bone: u16,
        ancestor: Option<u16>,
    ) -> Transform;

    /// Spawns the bones under `root` in their rest pose, each hand's grip below its best
    /// bone with `grip` on it, and returns the bone entities by index. Bones without a
    /// parent hang from `root`.
    fn spawn_bones(
        &self,
        commands: &mut Commands<'_, '_>,
        root: Entity,
        grip: impl Bundle + Clone,
    ) -> Vec<Entity>;
}

impl SkeletonExt for Skeleton {
    fn find_hand_joint(&self, hand: Hand, subtree: Option<u16>) -> Option<u16> {
        let names = match hand {
            Hand::Main => ["RightHandLocator", "RightHand"],
            Hand::Off => ["LeftHandLocator", "LeftHand"],
        };
        // Some exporters append digits to conventional locator names (e.g. RightHandLocator1).
        for name in names {
            let candidates =
                (0u16..).zip(&self.bones).filter(|(index, bone)| {
                    bone.name
                        .trim_end_matches(|c: char| c.is_ascii_digit())
                        .eq_ignore_ascii_case(name)
                        && subtree.is_none_or(|root| {
                            self.ancestors(*index).any(|i| i == root)
                        })
                });
            if let Some((index, _)) =
                candidates.min_by_key(|(_, bone)| bone.name.len())
            {
                return Some(index);
            }
        }
        None
    }

    fn grip(&self, hand: Hand) -> Option<u16> {
        let shoulder = match hand {
            Hand::Main => "RightArm",
            Hand::Off => "LeftArm",
        };
        self.find_hand_joint(hand, None)
            .or_else(|| self.find(shoulder))
    }

    /// Keeps the authored hierarchy available even when view-space entities are detached.
    fn ancestors(&self, bone: u16) -> impl Iterator<Item = u16> {
        // Bound by bone count so a malformed cyclic parent chain cannot spin forever.
        std::iter::successors(Some(bone), |&i| {
            self.bones.get(usize::from(i)).and_then(|bone| bone.parent)
        })
        .take(self.bones.len())
    }

    /// Accumulates parent transforms without decomposing possibly zero-scaled matrices.
    fn relative_pose(
        &self,
        pose: &Pose,
        bone: u16,
        ancestor: Option<u16>,
    ) -> Transform {
        self.ancestors(bone)
            .take_while(|&i| Some(i) != ancestor)
            .fold(Transform::IDENTITY, |child, i| {
                self.bone_transform(pose, i).mul_transform(child)
            })
    }

    fn bone_transform(&self, pose: &Pose, bone: u16) -> Transform {
        let (translation, rotation, scale) = pose.local(self, bone);
        Transform {
            translation,
            rotation,
            scale,
        }
    }

    fn spawn_bones(
        &self,
        commands: &mut Commands<'_, '_>,
        root: Entity,
        grip: impl Bundle + Clone,
    ) -> Vec<Entity> {
        let rest = Pose::rest(self.bones.len());
        let mut bones: Vec<Entity> = Vec::with_capacity(self.bones.len());
        for (index, bone) in (0u16..).zip(&self.bones) {
            let parent = bone
                .parent
                .and_then(|parent| bones.get(usize::from(parent)).copied())
                .unwrap_or(root);
            bones.push(
                commands
                    .spawn((
                        Bone,
                        Name::new(bone.name.clone()),
                        self.bone_transform(&rest, index),
                        Visibility::default(),
                        ChildOf(parent),
                    ))
                    .id(),
            );
        }
        for hand in [Hand::Main, Hand::Off] {
            if let Some(bone) = self.grip(hand)
                && let Some(&locator) = bones.get(usize::from(bone))
            {
                commands.spawn((
                    HandGrip(hand),
                    grip.clone(),
                    LOCATOR_ITEM,
                    ChildOf(locator),
                ));
            }
        }
        bones
    }
}

impl SkinnedModel {
    /// The components that draw this model skinned to `joints` with `skin`.
    pub(super) fn bundle(
        &self,
        skin: &Handle<StandardMaterial>,
        joints: Vec<Entity>,
    ) -> impl Bundle {
        (
            Mesh3d(Handle::clone(&self.mesh)),
            MeshMaterial3d(Handle::clone(skin)),
            SkinnedMesh {
                inverse_bindposes: Handle::clone(&self.inverse_bindposes),
                joints,
            },
            // Bounds come from the rest pose; animated limbs would be culled too early.
            NoFrustumCulling,
        )
    }
}

impl AvatarRig {
    /// Spawns the avatar under `player`: the root on its feet, its body facing `yaw`, the
    /// bones, and the skinned body on the root; and, under its `camera`, the first-person
    /// arms. Only the local avatar starts from saved config values.
    pub(super) fn spawn(
        &self,
        commands: &mut Commands<'_, '_>,
        (player, local, yaw): (Entity, bool, f32),
        camera: Option<Entity>,
        saved: Option<&AvatarSettings>,
        (texture, material): (&str, &Handle<StandardMaterial>),
    ) {
        let properties = &self.pack.properties;
        let root = commands
            .spawn((
                BodyYaw::facing(yaw),
                Transform::from_scale(Vec3::new(
                    properties.width_scale,
                    properties.height_scale,
                    properties.width_scale,
                ))
                .with_rotation(Quat::from_rotation_y(yaw)),
                Visibility::default(),
                AvatarOwner(player),
                ChildOf(player),
            ))
            .id();
        let skeleton = &self.pack.main.skeleton;
        let bones = skeleton.spawn_bones(commands, root, AvatarOwner(player));
        let mut animator = Animator::new(
            Arc::clone(&self.pack),
            u64::from(player.index_u32()),
        );
        let configs = saved.and_then(|saved| saved.configs.get(&self.id));
        for (name, value) in configs.into_iter().flatten() {
            animator.set_variable(name, *value);
        }
        animator.enable_sounds();
        animator.set_texture(texture);
        commands.entity(root).insert((
            super::sound::AvatarSounds::new(&self.sounds),
            HeldHands::default(),
            AvatarRoot {
                pack: Arc::clone(&self.pack),
                animator,
                bones: bones.clone(),
            },
            self.body.bundle(material, bones),
        ));
        if local {
            commands.entity(root).insert(LocalAvatar);
        }
        let (Some(camera), Some(arm), Some(model)) =
            (camera, self.pack.arm.as_ref(), self.arms.as_ref())
        else {
            return;
        };
        FirstPersonArms::spawn(
            commands,
            (player, camera),
            (&arm.skeleton, skeleton),
            (model, material),
        );
    }
}

impl AvatarRoot {
    /// Restores remote controller state on changes and on newly attached model roots.
    pub(super) fn sync_remote(
        clock: Res<'_, Time<Real>>,
        players: Query<'_, '_, RemoteWearer, Without<LocalPlayer>>,
        mut roots: Query<
            '_,
            '_,
            (&AvatarOwner, &mut Self, &mut ConfigDefaults),
        >,
    ) {
        for (owner, mut root, mut defaults) in &mut roots {
            let Ok((worn, clip, config)) = players.get(owner.0) else {
                continue;
            };
            // Wait for the requested model instead of applying its controller state to the fallback.
            if config.as_ref().is_some_and(|values| values.0 != worn.model) {
                continue;
            }
            let new = root.is_added();
            if let Some(config) = config
                && (new || config.is_changed())
            {
                defaults.0.retain(|key, original| {
                    let retained = config.1.iter().any(|(name, _)| name == key);
                    if !retained {
                        root.animator.set_variable(key, *original);
                    }
                    retained
                });
                for (key, value) in &config.1 {
                    // A peer may update only variables declared by this model's forms.
                    let public = root
                        .pack
                        .roulette
                        .buttons
                        .values()
                        .flat_map(|b| &b.forms)
                        .flat_map(|form| form.writes())
                        .any(|name| name == key);
                    if public
                        && let Some(original) = root.animator.variable(key)
                    {
                        defaults.0.entry(key.clone()).or_insert(original);
                        root.animator.set_variable(key, *value);
                    }
                }
            }
            if let Some(clip) = clip
                && (new || clip.is_changed())
            {
                let elapsed =
                    clip.age + clock.elapsed().saturating_sub(clip.received);
                if let Some(name) = &clip.name {
                    root.animator.play_extra_at(name, elapsed.as_secs_f32());
                } else {
                    root.animator.stop_extra();
                }
            }
        }
    }

    /// Runs each avatar's controllers for its player's state, turns the root with the body
    /// and writes every bone's pose.
    pub(super) fn animate(
        context: AvatarContext<'_>,
        players: Query<'_, '_, AnimationPlayer, With<Player>>,
        mut roots: Query<
            '_,
            '_,
            (
                &AvatarOwner,
                &mut Self,
                &mut BodyYaw,
                &mut Transform,
                &mut HeldHands,
            ),
        >,
        mut bones: Query<'_, '_, &mut Transform, (With<Bone>, Without<Self>)>,
    ) {
        let dt = context.dt();
        let classifier = context.classifier();
        for (owner, mut root, mut body, mut transform, mut held) in &mut roots {
            let Ok((parts, hand_parts, local, lock)) = players.get(owner.0)
            else {
                continue;
            };
            let hands = context.hands(hand_parts);
            let (main_hand, off_hand) = held.update(
                &classifier,
                hands.items(),
                hands.strokes(),
                hands.knap().is_some(),
            );
            let (_, _, velocity, _, look, _) = parts;
            body.follow(look.yaw, velocity.0, dt);
            transform.rotation = Quat::from_rotation_y(body.yaw);
            let state = context.state(parts, *body, &hands, local);
            let input = FrameInput::builder()
                .state(&state)
                .main_hand(main_hand)
                .off_hand(off_hand)
                .dt(dt)
                .render_dt(context.render_dt())
                .extra_locked(lock.is_some_and(|lock| lock.0))
                .build();
            let root = &mut *root;
            let pose = root.animator.update_player(&input);
            let skeleton = &root.pack.main.skeleton;
            for (index, &entity) in (0u16..).zip(&root.bones) {
                if let Ok(mut bone) = bones.get_mut(entity) {
                    bone.set_if_neq(skeleton.bone_transform(pose, index));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assets::AvatarAssets;
    use crate::tests::{rig_app, spawn_player};
    use voxel_player::{ArmsOverride, KnapArms, Look};

    /// The entity of the bone called `name`.
    fn bone(app: &mut App, name: &str) -> Entity {
        app.world_mut()
            .query_filtered::<(Entity, &Name), With<Bone>>()
            .iter(app.world())
            .find(|(_, n)| n.as_str() == name)
            .map(|(entity, _)| entity)
            .expect("bone exists")
    }

    /// Every bone of the shipped body and first-person arms gets one entity.
    #[test]
    fn rig_spawns_one_entity_per_bone() {
        let mut app = rig_app();
        spawn_player(&mut app, Look::default());
        app.update();
        let count = app
            .world_mut()
            .query_filtered::<(), With<Bone>>()
            .iter(app.world())
            .count();
        let assets = app.world().resource::<AvatarAssets>();
        let rig = &assets.rigs["default"];
        let arm = rig.pack.arm.as_ref().expect("arm model");
        assert_eq!(
            count,
            rig.pack.main.skeleton.bones.len() + arm.skeleton.bones.len()
        );
    }

    /// A new player after leaving the world gets exactly one avatar.
    #[test]
    fn reentering_the_world_attaches_once() {
        let mut app = rig_app();
        let first = spawn_player(&mut app, Look::default());
        app.update();
        app.world_mut().entity_mut(first).despawn();
        spawn_player(&mut app, Look::default());
        app.update();
        app.update();
        let roots = app
            .world_mut()
            .query::<&AvatarRoot>()
            .iter(app.world())
            .count();
        assert_eq!(roots, 1);
    }

    /// Each hand's grip is its locator bone.
    #[test]
    fn locators_carry_hand_grips() {
        let mut app = rig_app();
        spawn_player(&mut app, Look::default());
        app.update();
        for (locator, hand) in [
            ("RightHandLocator", Hand::Main),
            ("LeftHandLocator", Hand::Off),
        ] {
            let locator = bone(&mut app, locator);
            let world = app.world_mut();
            let grips: Vec<HandGrip> = world
                .query::<(&HandGrip, &ChildOf)>()
                .iter(world)
                .filter(|(_, parent)| parent.parent() == locator)
                .map(|(grip, _)| *grip)
                .collect();
            assert_eq!(grips, [HandGrip(hand)]);
        }
    }

    /// The head's forward direction after the view pitches by `pitch` and turns `yaw` from
    /// the standing body.
    fn head_forward(pitch: f32, yaw: f32) -> Vec3 {
        let mut app = rig_app();
        spawn_player(&mut app, Look { yaw, pitch });
        for _ in 0..30 {
            app.update();
        }
        let head = bone(&mut app, "Head");
        app.world()
            .get::<GlobalTransform>(head)
            .expect("posed")
            .forward()
            .into()
    }

    /// Looking up turns the model's head up.
    #[test]
    fn looking_up_raises_the_head() {
        let level = head_forward(0., 0.);
        let up = head_forward(0.5, 0.);
        assert!(up.y > level.y + 0.3, "level {level}, up {up}");
    }

    /// While knapping, both hands hold the pack's `knap` pose.
    #[test]
    fn knapping_sets_the_knap_category() {
        let mut app = rig_app();
        let player = spawn_player(&mut app, Look::default());
        app.world_mut()
            .entity_mut(player)
            .insert(ArmsOverride(Some(KnapArms::Ready)));
        for _ in 0..30 {
            app.update();
        }
        let world = app.world_mut();
        let root = world
            .query::<&AvatarRoot>()
            .single(world)
            .expect("one avatar");
        let skeleton = &root.pack.main.skeleton;
        let pose = root.animator.pose();
        // `hold_mainhand:knap` turns RightArm [-50, 15, 0]; YSM negates X and Y.
        let right =
            pose.bone(skeleton.find("RightArm").expect("bone")).rotation;
        let expected = Vec3::new(50f32, -15., 0.).map(f32::to_radians);
        assert!(right.abs_diff_eq(expected, 0.03), "{right}");
        let left = pose.bone(skeleton.find("LeftArm").expect("bone")).rotation;
        let expected = Vec3::new(45f32, 15., 0.).map(f32::to_radians);
        assert!(left.abs_diff_eq(expected, 0.03), "{left}");
    }

    /// A new avatar's body faces where its player looks.
    #[test]
    fn body_starts_facing_the_view() {
        let mut app = rig_app();
        spawn_player(&mut app, Look { yaw: 2., pitch: 0. });
        app.update();
        let world = app.world_mut();
        let body = world.query::<&BodyYaw>().single(world).expect("one body");
        assert!((body.yaw - 2.).abs() < 1e-5, "{}", body.yaw);
    }

    /// Turning the view left (positive yaw) turns the head toward -X.
    #[test]
    fn turning_left_turns_the_head_left() {
        let ahead = head_forward(0., 0.);
        let left = head_forward(0., 0.5);
        assert!(left.x < ahead.x - 0.3, "ahead {ahead}, left {left}");
    }
}
