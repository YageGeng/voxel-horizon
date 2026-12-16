//! Client-only skinning and distance-driven locomotion for fixed, non-wearable wildlife.

mod assets;

use bevy::{
    camera::{
        primitives::{Aabb, Frustum, Sphere},
        visibility::NoAutoAabb,
    },
    mesh::skinning::{SkinnedMesh, SkinnedMeshInverseBindposes},
    prelude::*,
};
use typed_builder::TypedBuilder;
use voxel_core::{AnimalAction, AnimalKind, GameState};
use voxel_player::{AnimalMotion, AnimalTarget, PlayerSet};
use voxel_ysm::{animation::NumericClips, pose::Pose};

use crate::rig::{Bone, SkeletonExt};
use assets::{Model, WildlifeAssets};

/// Sampling is separately ordered so presentation and diagnostics can inspect the final pose.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, SystemSet)]
pub struct WildlifeAnimation;

pub(super) struct WildlifePlugin;

impl Plugin for WildlifePlugin {
    /// Reconcile visible lifetimes after network presentation and pose before propagation.
    fn build(&self, app: &mut App) {
        app.init_resource::<WildlifeAssets>()
            .add_systems(OnEnter(GameState::InGame), WildlifeAssets::start)
            .add_systems(OnExit(GameState::InGame), WildlifeAssets::clear)
            .add_systems(
                Update,
                (
                    WildlifeAssets::upload
                        .run_if(WildlifeAssets::loading)
                        .run_if(resource_exists::<Assets<Mesh>>)
                        .run_if(resource_exists::<Assets<Image>>)
                        .run_if(
                            resource_exists::<
                                Assets<SkinnedMeshInverseBindposes>,
                            >,
                        ),
                    // Reuse live material handles across a shader toggle and follow classic twilight.
                    WildlifeAssets::lighting.run_if(
                        resource_exists::<voxel_render::ShaderOptions>
                            .and_then(
                            resource_changed::<WildlifeAssets>
                                .or_eager(
                                    resource_changed::<
                                        voxel_render::ShaderOptions,
                                    >,
                                )
                                .or_eager(
                                    |options: Res<
                                        '_,
                                        voxel_render::ShaderOptions,
                                    >| {
                                        options.classic
                                    },
                                ),
                        ),
                    ),
                    WildlifeRig::attach.run_if(
                        any_match_filter::<(
                            With<AnimalTarget>,
                            Without<WildlifeRig>,
                        )>,
                    ),
                    WildlifeRig::animate
                        .in_set(WildlifeAnimation)
                        .run_if(any_with_component::<WildlifeRig>),
                )
                    .chain()
                    .after(PlayerSet::Interact)
                    .run_if(in_state(GameState::InGame)),
            );
    }
}

/// Per-life CPU state. The skin alone owns the ordered joints and the species cache owns assets.
#[derive(Component, TypedBuilder)]
#[builder(builder_method(vis = "pub(self)"), builder_type(vis = "pub(self)"))]
pub struct WildlifeRig {
    #[builder(default)]
    pose: Pose,
    #[builder(default)]
    previous: Vec<Transform>,
    #[builder(default)]
    clip: AnimalAction,
    #[builder(default)]
    blend_start: f64,
    #[builder(default)]
    phase: f32,
    #[builder(default)]
    next_sample: f64,
    #[builder(default)]
    moving_until: f64,
    last_feet: Vec3,
}

type Body<'a> = (
    &'a AnimalTarget,
    &'a AnimalMotion,
    &'a Transform,
    &'a Visibility,
    &'a mut WildlifeRig,
    // Box fallbacks retain the attachment marker but have no joint animation work.
    &'a SkinnedMesh,
);
type Cameras<'w, 's> = Query<
    'w,
    's,
    (&'static Camera, &'static GlobalTransform, &'static Frustum),
    With<Camera3d>,
>;

impl WildlifeRig {
    /// Skin the existing selection root directly. No player, grips or first-person arms are added.
    fn attach(
        mut commands: Commands<'_, '_>,
        assets: Res<'_, WildlifeAssets>,
        animals: Query<
            '_,
            '_,
            (Entity, &AnimalTarget, &Transform),
            Without<Self>,
        >,
    ) {
        for (entity, target, transform) in &animals {
            let Some(model) = assets.ready.get(&target.kind) else {
                continue;
            };
            match model {
                Model::Skinned {
                    body,
                    skeleton,
                    material,
                    ..
                } => {
                    let joints = skeleton.spawn_joints(&mut commands, entity);
                    // The authored tail, unfolded wing and lowered neck all fit inside this box.
                    commands.entity(entity).insert((
                        body.skinned(material, joints),
                        NoAutoAabb,
                        Aabb::from_min_max(
                            Vec3::new(-1.6, -0.35, -2.),
                            Vec3::new(1.6, 2.7, 2.),
                        ),
                    ));
                },
                Model::Box { mesh, material } => {
                    commands.spawn((
                        Mesh3d(mesh.clone()),
                        MeshMaterial3d(material.clone()),
                        Transform::from_translation(
                            Vec3::Y * target.kind.size().y * 0.5,
                        ),
                        ChildOf(entity),
                    ));
                },
            };
            let phase = (target.id.wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 40)
                as f32
                / 16_777_216.;
            commands.entity(entity).insert(
                Self::builder()
                    .last_feet(transform.translation)
                    .phase(phase)
                    .build(),
            );
        }
    }

    /// Track horizontal travel even during culled frames, stopping the gait when blocked.
    fn advance(
        &mut self,
        target: &AnimalTarget,
        motion: &AnimalMotion,
        feet: Vec3,
        now: f64,
    ) -> AnimalAction {
        use AnimalAction::*;
        let traveled = feet.xz().distance(self.last_feet.xz());
        self.last_feet = feet;
        if motion.reset || traveled > 3. {
            self.phase = 0.;
            self.moving_until = 0.;
            self.next_sample = 0.;
            self.previous.clear();
        }
        // Each planted heel/toe travels for a quarter cycle. Center root travel
        // between the shortest and longest measured contacts (16 model units/block).
        // The two sailbuck fast gaits have the same grounded arc and different return arcs.
        let stride = match (target.kind, motion.action) {
            (AnimalKind::Sailbuck, Walk) => 1.0284,
            (AnimalKind::Sailbuck, Follow | Flee) => 1.1349,
            (AnimalKind::Hazelcurl, Walk) => 0.3975,
            (AnimalKind::Hazelcurl, Follow) => 0.4138,
            (AnimalKind::Hazelcurl, Flee) => 0.4219,
            (AnimalKind::Reedheron, Walk) => 0.7160,
            (AnimalKind::Reedheron, Follow) => 0.9325,
            (AnimalKind::Reedheron, Flee) => 1.1379,
            (AnimalKind::Reedheron, Wade) => 0.6526,
            (_, other) => return other,
        };
        if traveled > 0.0001 && traveled <= 3. && !motion.reset {
            self.phase = (self.phase + traveled / stride).fract();
            self.moving_until = now + 0.1;
        }
        if now >= self.moving_until {
            Idle
        } else {
            motion.action
        }
    }

    /// Distant animals sample at 20 or 10 Hz. A conservative sphere covers all approved clips.
    fn interval(cameras: &Cameras<'_, '_>, feet: Vec3) -> Option<f64> {
        let sphere = Sphere {
            center: (feet + Vec3::Y * 0.9).into(),
            radius: 2.4,
        };
        let mut distance = f32::INFINITY;
        let mut active = false;
        for (camera, transform, frustum) in cameras {
            if !camera.is_active {
                continue;
            }
            active = true;
            if frustum.intersects_sphere(&sphere, true) {
                distance = distance
                    .min(feet.distance_squared(transform.translation()));
            }
        }
        if !active || distance <= 400. {
            Some(0.)
        } else if distance <= 1600. {
            Some(0.05)
        } else if distance.is_finite() {
            Some(0.1)
        } else {
            None
        }
    }

    /// Convert replicated action age or accumulated stride phase into authored clip seconds.
    fn sample(&mut self, clips: &NumericClips, motion: &AnimalMotion, id: u64) {
        use AnimalAction::*;
        let name = self.clip.clip();
        let Some((length, _)) = clips.timing(name) else {
            return;
        };
        let seconds = match self.clip {
            Walk | Follow | Flee | Wade => self.phase * length,
            Eat => motion.elapsed,
            _ => {
                motion.elapsed
                    + ((id.wrapping_mul(137) % 997) as f32 / 997.) * length
            },
        };
        clips.sample(name, seconds, &mut self.pose);
    }

    /// Blend from the actually displayed local pose, using shortest-arc rotation over 120 ms.
    fn animate(
        time: Res<'_, Time<Real>>,
        assets: Res<'_, WildlifeAssets>,
        cameras: Cameras<'_, '_>,
        mut bodies: Query<'_, '_, Body<'_>, Without<Bone>>,
        mut bones: Query<'_, '_, &mut Transform, With<Bone>>,
    ) {
        let now = time.elapsed_secs_f64();
        for (target, motion, transform, visible, mut rig, skin) in &mut bodies {
            let Some(Model::Skinned {
                skeleton,
                clips: Some(clips),
                ..
            }) = assets.ready.get(&target.kind)
            else {
                continue;
            };
            let action =
                rig.advance(target, motion, transform.translation, now);
            if *visible == Visibility::Hidden {
                continue;
            }
            let Some(interval) =
                Self::interval(&cameras, transform.translation)
            else {
                rig.next_sample = 0.;
                rig.previous.clear();
                continue;
            };
            if rig.clip == action && now < rig.next_sample {
                continue;
            }
            let rig = &mut *rig;
            if rig.clip != action {
                rig.previous.clear();
                if rig.next_sample > 0. && !motion.reset {
                    rig.previous.extend(
                        skin.joints.iter().filter_map(|&joint| {
                            bones.get(joint).ok().copied()
                        }),
                    );
                }
                rig.blend_start = now;
                rig.clip = action;
            }
            rig.next_sample = now + interval;
            rig.sample(clips, motion, target.id);
            let alpha = ((now - rig.blend_start) / 0.12).clamp(0., 1.) as f32;
            for (index, &entity) in skin.joints.iter().enumerate() {
                let Ok(mut joint) = bones.get_mut(entity) else {
                    continue;
                };
                let mut pose = skeleton.bone_transform(&rig.pose, index as u16);
                if alpha < 1.
                    && let Some(from) = rig.previous.get(index)
                {
                    pose.translation =
                        from.translation.lerp(pose.translation, alpha);
                    pose.rotation = from.rotation.slerp(pose.rotation, alpha);
                }
                joint.set_if_neq(pose);
            }
        }
    }
}

#[cfg(test)]
mod tests;
