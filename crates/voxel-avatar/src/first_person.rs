//! First person: the body is hidden so it never blocks the view, and the pack's arm model
//! (`arm.json`) hangs from the camera, placed as Minecraft places its first-person arm and
//! adapted to YSM's model space as YSM does.

use std::f32::consts::PI;

use bevy::light::NotShadowCaster;
use bevy::prelude::*;
use voxel_inventory::Item;
use voxel_ysm::geometry::Skeleton;
use voxel_ysm::pose::Pose;

use super::assets::SkinnedModel;
use super::context::{AvatarContext, AvatarHands, HandParts};
use super::rig::{AvatarRoot, Bone, LOCATOR_ITEM, SkeletonExt};
use super::{AvatarOwner, FirstPersonGrip, HandGrip, LocalAvatar};
use voxel_player::{Hand, KnapArms, KnapCore, LocalPlayer};

/// Seconds a newly held item takes to rise into view.
const EQUIP: f32 = 0.15;

/// How far both arms rise above Minecraft's empty-hand pose, in blocks, so the fist shows
/// under the item it holds.
const ARM_LIFT: f32 = 0.12;

/// How much the first-person arms shrink toward the eye. Perspective cannot tell a smaller,
/// nearer arm from Minecraft's, but the nearer one stays inside the player's collision
/// radius instead of sinking into the wall being mined.
pub(super) const FIRST_PERSON_SCALE: f32 = 0.2;

/// Where the left hand holds the flake, from its centre in camera space (metres): below the
/// lower-left edge and behind the face, so the fist props the flake up without covering a
/// cell.
const KNAP_HOLD: Vec3 = Vec3::new(-0.04, -0.085, -0.03);

/// Where the hammer hand waits, up and to the right of the flake's centre.
const KNAP_RAISED: Vec3 = Vec3::new(0.11, 0.06, 0.03);

/// How much higher the hammer hand draws back before a blow.
const KNAP_DRAW: f32 = 0.05;

/// Where the hammer hand lands, just in front of the flake's face.
const KNAP_LANDED: Vec3 = Vec3::new(0.04, 0.01, 0.03);

/// The pack's first-person arms under the player camera.
#[derive(Component)]
pub(super) struct FirstPersonArms {
    /// Arm bone entities by skeleton index.
    pub bones: Vec<Entity>,
    /// Non-root bone indices and entities inside either limb subtree, precomputed at spawn.
    limb_bones: Vec<(u16, Entity)>,
    /// Each hand's arm (main, off).
    pub limbs: [Limb; 2],
}

/// One hand's arm in the first-person model.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Limb {
    /// The arm's root bone.
    pub root: Option<u16>,
    /// The joint and joint-local point shared by held items and knapping.
    pub grip: Option<(u16, Vec3)>,
    /// The hand's equip motion.
    pub equip: Equip,
}

impl Limb {
    /// Resolves the shoulder and the point on its subtree shared by items and knapping.
    pub(super) fn new(arm: &Skeleton, body: &Skeleton, hand: Hand) -> Self {
        let shoulder = match hand {
            Hand::Main => "RightArm",
            Hand::Off => "LeftArm",
        };
        let root = arm.find(shoulder);
        let grip = root.map(|root| {
            if let Some(index) = arm.find_hand_joint(hand, Some(root)) {
                return (index, Vec3::ZERO);
            }
            // Rigid arm meshes can omit all wrist joints. Both pivots are in authored
            // model space, so their difference places the hand relative to the shoulder.
            let offset = body
                .find_hand_joint(hand, None)
                .and_then(|i| body.bones.get(usize::from(i)))
                .zip(arm.bones.get(usize::from(root)))
                .map_or(Vec3::ZERO, |(wrist, shoulder)| {
                    wrist.pivot - shoulder.pivot
                });
            (root, offset)
        });
        Self {
            root,
            grip,
            equip: Equip::default(),
        }
    }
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
    /// Advances by `dt` seconds with the hand now holding `item`.
    fn update(&mut self, item: Option<Item>, dt: f32) {
        if self.held != item {
            self.held = item;
            self.lowered = 1.;
        }
        self.lowered = (self.lowered - dt / EQUIP).max(0.);
    }
}

/// View-space placement for a gameplay hand.
trait HandPose {
    /// Places the arm in view space with the current swing and equip offsets.
    fn arm_in_view(self, swing: Option<f32>, equip: f32) -> Mat4;

    /// Combines the hand placement with the arm root's model-space pose.
    fn arm_transform(
        self,
        swing: Option<f32>,
        equip: f32,
        offset: Vec3,
        model: Transform,
    ) -> Transform;
}

impl HandPose for Hand {
    /// Where Minecraft holds this hand's first-person arm in view space, `swing` through a
    /// swing and lowered by `equip` (1 fully lowered), followed by YSM's step from Minecraft's
    /// arm space into its own model space (a half turn about Z and a shift to the shoulder).
    fn arm_in_view(self, swing: Option<f32>, equip: f32) -> Mat4 {
        // Mirror the placement for the left (off) hand.
        let f = match self {
            Self::Main => 1.,
            Self::Off => -1.,
        };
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

    /// The transform of this hand's arm root under the first-person holder: its view
    /// placement (`arm_in_view` moved by `offset`) followed by the arm root's model-space pose.
    /// The placement has unit scale, so it decomposes safely; composing the bone transform afterwards
    /// keeps a pack's zero scale from turning the rotation into NaN.
    fn arm_transform(
        self,
        swing: Option<f32>,
        equip: f32,
        offset: Vec3,
        model: Transform,
    ) -> Transform {
        Transform::from_matrix(
            Mat4::from_translation(offset) * self.arm_in_view(swing, equip),
        )
        .mul_transform(model)
    }
}

/// First-person arm placement during a knapping action.
trait KnappingPose {
    /// Finds a hand's target in camera space.
    fn hand_target(self, hand: Hand) -> Vec3;

    /// Rotates and translates the arm to put its grip at the target.
    fn place(self, hand: Hand, arm: Transform, reach: Vec3) -> Transform;
}

impl KnappingPose for KnapArms {
    /// Where `hand` belongs in camera space while knapping: the left hand under the flake,
    /// the hammer hand waiting up and to its right. Through a blow the hammer hand draws
    /// back, comes down onto the flake at 70% and returns.
    fn hand_target(self, hand: Hand) -> Vec3 {
        let flake = KnapCore::VIEW.translation;
        if hand == Hand::Off {
            return flake + KNAP_HOLD;
        }
        let raised = flake + KNAP_RAISED;
        let Self::Blow { phase } = self else {
            return raised;
        };
        let drawn = raised + Vec3::Y * KNAP_DRAW;
        let landed = flake + KNAP_LANDED;
        if phase < 0.4 {
            raised.lerp(drawn, phase / 0.4)
        } else if phase < 0.7 {
            drawn.lerp(landed, (phase - 0.4) / 0.3)
        } else {
            landed.lerp(raised, (phase - 0.7) / 0.3)
        }
    }

    /// `arm` (an arm root under the first-person holder) turned about its shoulder until
    /// the grip `reach` from it points at `hand`'s target, then shifted the rest of the way,
    /// so the arm still comes in from the edge of the view.
    fn place(self, hand: Hand, mut arm: Transform, reach: Vec3) -> Transform {
        // The holder sits at the eye, only scaled, so camera space divides into it.
        let target = self.hand_target(hand) / FIRST_PERSON_SCALE;
        let shoulder = arm.translation;
        let grip = arm.transform_point(reach) - shoulder;
        if let (Some(from), Some(to)) =
            (grip.try_normalize(), (target - shoulder).try_normalize())
        {
            // The shoulder is the arm's origin, so turning about it turns in place.
            arm.rotate(Quat::from_rotation_arc(from, to));
        }
        arm.translation += target - arm.transform_point(reach);
        arm
    }
}

/// The body whose visibility follows the local camera.
type LocalBody = (
    &'static AvatarRoot,
    &'static mut Visibility,
    &'static AvatarOwner,
);

/// The arms whose visibility and pose follow the local camera and player.
type LocalArms = (
    &'static mut FirstPersonArms,
    &'static mut Visibility,
    &'static AvatarOwner,
);

impl FirstPersonArms {
    /// Spawns the first-person arm holder under `camera`, detaching the two shoulders onto
    /// the holder, zero-scaling stray non-limb bones once, and attaching each hand's grip.
    pub(super) fn spawn(
        commands: &mut Commands<'_, '_>,
        (player, camera): (Entity, Entity),
        (arm, body): (&Skeleton, &Skeleton),
        (model, material): (&SkinnedModel, &Handle<StandardMaterial>),
    ) {
        let holder = commands
            .spawn((
                Transform::from_scale(Vec3::splat(FIRST_PERSON_SCALE)),
                Visibility::Hidden,
                AvatarOwner(player),
                LocalAvatar,
                ChildOf(camera),
            ))
            .id();
        let limbs =
            [Hand::Main, Hand::Off].map(|hand| Limb::new(arm, body, hand));
        let rest = Pose::rest(arm.bones.len());
        let mut bones: Vec<Entity> = Vec::with_capacity(arm.bones.len());
        let mut limb_bones: Vec<(u16, Entity)> = Vec::new();
        for (index, bone) in (0u16..).zip(&arm.bones) {
            let is_root = limbs.iter().any(|limb| limb.root == Some(index));
            // Only joints in a limb subtree contribute geometry in first person; stray
            // bones stay zero-scaled from spawn so `pose` never needs to touch them.
            let in_limb = is_root
                || arm
                    .ancestors(index)
                    .any(|i| limbs.iter().any(|limb| limb.root == Some(i)));
            let parent = bone
                .parent
                .filter(|_| !is_root)
                .and_then(|parent| bones.get(usize::from(parent)).copied())
                .unwrap_or(holder);
            let transform = if in_limb {
                arm.bone_transform(&rest, index)
            } else {
                Transform::from_scale(Vec3::ZERO)
            };
            let entity = commands
                .spawn((
                    Bone,
                    Name::new(bone.name.clone()),
                    transform,
                    Visibility::default(),
                    ChildOf(parent),
                ))
                .id();
            bones.push(entity);
            if in_limb && !is_root {
                limb_bones.push((index, entity));
            }
        }
        for (hand, limb) in [Hand::Main, Hand::Off].into_iter().zip(&limbs) {
            if let Some((bone, offset)) = limb.grip
                && let Some(&locator) = bones.get(usize::from(bone))
            {
                // Both `offset` and `LOCATOR_ITEM.translation` are in the parent joint's
                // unrotated local frame.
                commands.spawn((
                    HandGrip(hand),
                    FirstPersonGrip,
                    AvatarOwner(player),
                    LOCATOR_ITEM
                        .with_translation(offset + LOCATOR_ITEM.translation),
                    ChildOf(locator),
                ));
            }
        }
        commands.entity(holder).insert((
            Self {
                bones: bones.clone(),
                limb_bones,
                limbs,
            },
            model.bundle(material, bones),
            // The arms are part of the view, not the world.
            NotShadowCaster,
        ));
    }

    /// Shows the arms and hides the body while the camera looks through the eyes, and the
    /// reverse otherwise; then poses the arms.
    pub(super) fn follow(
        context: AvatarContext<'_>,
        player: Single<'_, '_, (Entity, HandParts<'static>), With<LocalPlayer>>,
        mut bodies: Query<
            '_,
            '_,
            LocalBody,
            (With<LocalAvatar>, Without<Self>),
        >,
        mut arms: Query<
            '_,
            '_,
            LocalArms,
            (With<LocalAvatar>, Without<AvatarRoot>),
        >,
        mut bones: Query<'_, '_, &mut Transform, With<Bone>>,
    ) {
        let through_eyes = context.through_eyes();
        let (shown, hidden) = (Visibility::Inherited, Visibility::Hidden);
        let (player, hand_parts) = *player;
        let Some((root, mut body, _)) =
            bodies.iter_mut().find(|(_, _, owner)| owner.0 == player)
        else {
            return;
        };
        body.set_if_neq(if through_eyes { hidden } else { shown });
        let hands = context.hands(hand_parts);
        for (mut arms, mut visibility, owner) in &mut arms {
            if owner.0 != player {
                continue;
            }
            visibility.set_if_neq(if through_eyes { shown } else { hidden });
            if through_eyes {
                arms.pose(&hands, context.dt(), root, &mut bones);
            }
        }
    }

    /// Poses the arm bones: the pack's first-person animation on every bone, and
    /// Minecraft's placement, swing and equip on the two arm roots. The left arm shows only
    /// while the off hand holds something or knapping takes it.
    fn pose(
        &mut self,
        hands: &AvatarHands<'_>,
        dt: f32,
        root: &AvatarRoot,
        bones: &mut Query<'_, '_, &mut Transform, With<Bone>>,
    ) {
        let (Some(arm), Some(pose)) =
            (root.pack.arm.as_ref(), root.animator.arm_pose())
        else {
            return;
        };
        let knap = hands.knap();
        let items = hands.items();
        for (limb, item) in self.limbs.iter_mut().zip(items) {
            limb.equip.update(item, dt);
        }
        let [_, off_item] = items;
        let left_shown = off_item.is_some() || knap.is_some();
        for &(index, entity) in &self.limb_bones {
            if let Ok(mut transform) = bones.get_mut(entity) {
                transform.set_if_neq(arm.skeleton.bone_transform(pose, index));
            }
        }
        for (hand, limb) in [Hand::Main, Hand::Off].into_iter().zip(&self.limbs)
        {
            let Some(index) = limb.root else {
                continue;
            };
            let Some(&entity) = self.bones.get(usize::from(index)) else {
                continue;
            };
            let Ok(mut transform) = bones.get_mut(entity) else {
                continue;
            };
            if hand == Hand::Off && !left_shown {
                transform.set_if_neq(Transform::from_scale(Vec3::ZERO));
                continue;
            }
            let lowered = limb.equip.lowered;
            // Detached shoulders still inherit animation from their original parents.
            let model = arm.skeleton.relative_pose(pose, index, None);
            let placed = match knap {
                // Knapping moves the arm so its hand lands on its place by the flake.
                Some(knap) => knap.place(
                    hand,
                    hand.arm_transform(None, lowered, Vec3::ZERO, model),
                    // Follow forearm and locator animation while reaching for the flake.
                    limb.grip.map_or(Vec3::ZERO, |(grip, offset)| {
                        arm.skeleton
                            .relative_pose(pose, grip, limb.root)
                            .transform_point(offset)
                    }),
                ),
                None => hand.arm_transform(
                    hands.stroke(hand),
                    lowered,
                    Vec3::Y * ARM_LIFT,
                    model,
                ),
            };
            transform.set_if_neq(placed);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{rig_app, spawn_player};
    use voxel_player::{
        ArmsOverride, CameraMode, Look, PlayerCamera, PlayerView,
    };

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

    /// The camera-space position of the first-person arm bone called `name`.
    fn arm_bone_in_view(app: &mut App, name: &str) -> Vec3 {
        let world = app.world_mut();
        let camera = *world
            .query_filtered::<&GlobalTransform, With<PlayerCamera>>()
            .single(world)
            .expect("camera");
        let arms = world
            .query::<&FirstPersonArms>()
            .single(world)
            .expect("arms")
            .bones
            .clone();
        let bone = arms
            .into_iter()
            .find(|&e| world.get::<Name>(e).is_some_and(|n| n.as_str() == name))
            .expect("arm bone");
        let at = world
            .get::<GlobalTransform>(bone)
            .expect("posed")
            .translation();
        camera.affine().inverse().transform_point3(at)
    }

    /// Parenting both shoulders under an offset joint preserves their camera and grip poses.
    #[test]
    fn parented_shoulders_match_root_shoulders() {
        use crate::assets::AvatarRig;
        use voxel_ysm::{
            library::Source,
            pack::{Manifest, Pack},
        };

        let source = Source::Folder(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../assets/ysm/default"),
        );
        let manifest = source.manifest().expect("shipped manifest");
        let mut files = Manifest::parse(&manifest)
            .expect("manifest")
            .read_source(&source, false)
            .expect("shipped files");
        let mut geometry: serde_json::Value =
            serde_json::from_slice(&files["models/arm.json"])
                .expect("shipped arms");
        let joints = geometry["minecraft:geometry"][0]["bones"]
            .as_array_mut()
            .expect("bones");
        for joint in &mut *joints {
            if joint["parent"].is_null() {
                joint["parent"] = "Arm".into();
            }
        }
        joints.push(serde_json::json!({"name":"Arm", "pivot":[1,27,-2]}));
        joints.push(serde_json::json!({"name":"bb_main", "pivot":[0,4,0]}));

        // Move the shoulder by the same animated offset, once locally and once via its parent.
        let [mut original, mut parented] = ["RightArm", "Arm"].map(|joint| {
            if joint == "Arm" {
                let bytes = serde_json::to_vec(&geometry).expect("geometry");
                files.insert("models/arm.json".into(), bytes);
            }
            let animation = serde_json::json!({
                "animations": {"parallel0": {
                    "loop": true,
                    "bones": {joint: {"position": [2, 3, 4]}}
                }}
            });
            let bytes = serde_json::to_vec(&animation).expect("animation");
            files.insert("animations/fp.arm.animation.json".into(), bytes);
            let spec = Manifest::parse(&manifest).expect("manifest");
            let (pack, _) = Pack::build(spec, &files, None).expect("pack");
            AvatarRig::test_app(pack)
        });
        for app in [&mut original, &mut parented] {
            app.insert_resource(PlayerView::First);
            spawn_player(app, Look::default());
            for _ in 0..12 {
                app.update();
            }
        }
        for name in ["RightArm", "RightHandLocator"] {
            assert!(
                arm_bone_in_view(&mut original, name)
                    .abs_diff_eq(arm_bone_in_view(&mut parented, name), 1e-6),
                "{name}"
            );
        }
        let world = parented.world_mut();
        let body = world.query::<&AvatarRoot>().single(world).expect("body");
        let parent = body
            .pack
            .arm
            .as_ref()
            .expect("arm")
            .skeleton
            .find("Arm")
            .expect("parent");
        assert!(
            body.animator
                .arm_pose()
                .expect("pose")
                .bone(parent)
                .position
                .length()
                > 0.1
        );
        let (holder, arms) = world
            .query::<(Entity, &FirstPersonArms)>()
            .single(world)
            .expect("arms");
        for &entity in &arms.bones {
            let name = world.get::<Name>(entity).expect("joint").as_str();
            if matches!(name, "RightArm" | "LeftArm") {
                assert_eq!(
                    world.get::<ChildOf>(entity).expect("shoulder").parent(),
                    holder
                );
            } else if matches!(name, "Arm" | "bb_main") {
                assert_eq!(
                    world.get::<Transform>(entity).expect("stray").scale,
                    Vec3::ZERO
                );
            }
        }
    }

    /// While knapping each hand reaches its place by the flake, and the hammer hand rises
    /// and falls with a blow.
    #[test]
    fn knapping_hands_meet_the_flake() {
        let mut app = rig_app();
        app.insert_resource(PlayerView::First);
        let player = spawn_player(&mut app, Look::default());
        app.world_mut()
            .entity_mut(player)
            .insert(ArmsOverride(Some(KnapArms::Ready)));
        for _ in 0..3 {
            app.update();
        }
        for (name, hand) in [
            ("LeftHandLocator", Hand::Off),
            ("RightHandLocator", Hand::Main),
        ] {
            let at = arm_bone_in_view(&mut app, name);
            let target = KnapArms::Ready.hand_target(hand);
            assert!(
                at.abs_diff_eq(target, 2e-3),
                "{name} at {at}, wants {target}"
            );
        }
        // The holding fist sits behind the flake's face, where the flake hides it.
        let behind = KnapCore::VIEW
            .compute_affine()
            .inverse()
            .transform_point3(KnapArms::Ready.hand_target(Hand::Off));
        assert!(behind.z < -0.02, "the fist is behind the flake: {behind}");
        let raised = KnapArms::Blow { phase: 0.4 }.hand_target(Hand::Main);
        let landed = KnapArms::Blow { phase: 0.7 }.hand_target(Hand::Main);
        assert!(
            raised.y > landed.y + 0.03,
            "the blow comes down: {raised} → {landed}"
        );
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
        let player = spawn_player(&mut app, Look::default());
        let left_scale = |app: &mut App| {
            let world = app.world_mut();
            let (arms,) = world
                .query::<(&FirstPersonArms,)>()
                .single(world)
                .expect("arms");
            let [_, off] = arms.limbs;
            let entity = off
                .root
                .and_then(|left| arms.bones.get(usize::from(left)).copied())
                .expect("left arm");
            world.get::<Transform>(entity).expect("posed").scale
        };
        app.update();
        app.update();
        assert_eq!(left_scale(&mut app), Vec3::ZERO);
        app.world_mut()
            .entity_mut(player)
            .insert(ArmsOverride(Some(KnapArms::Ready)));
        app.update();
        assert!(left_scale(&mut app).length() > 0.5);
    }
}
