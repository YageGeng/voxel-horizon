//! The avatar skeleton built from the shape file: one entity per element, posed by Bevy's
//! animation player through a graph with one node per animation and body group.

use std::collections::HashMap;

use bevy::animation::{AnimatedBy, graph::AnimationNodeIndex};
use bevy::image::{ImageLoaderSettings, ImageSampler};
use bevy::prelude::*;
use typed_builder::TypedBuilder;

use super::clip::JointTable;
use super::playback::LayerBlend;
use super::shape::{AnimationEnd, BodyGroup, PlayerShape, ShapeFile, UNITS};
use super::view::PitchShare;
use super::{Hand, HandGrip, RightHandGrip};
use crate::Player;

/// Session assets of the avatar: the requested shape and skin, and the rig once built.
#[derive(Resource)]
pub(super) struct AvatarAssets {
    /// The shape file, loaded asynchronously.
    pub shape: Handle<PlayerShape>,
    /// The skin material shared by every part.
    pub skin: Handle<StandardMaterial>,
    /// Meshes, clips and the animation graph, built once the shape has loaded.
    pub rig: Option<AvatarRig>,
}

/// One animation: its length, whether it loops, and its graph node in each body group it
/// drives (indexed by [`BodyGroup::index`]).
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct ClipNodes {
    /// Length in seconds.
    pub duration: f32,
    /// Whether it starts over after the last frame; other clips hold it.
    pub repeat: bool,
    /// The node per body group, `None` where the animation does not drive the group.
    pub groups: [Option<AnimationNodeIndex>; BodyGroup::ALL.len()],
}

impl ClipNodes {
    /// The node driving `group`, if the animation drives it.
    pub(super) fn node(&self, group: BodyGroup) -> Option<AnimationNodeIndex> {
        self.groups.get(group.index() as usize).copied().flatten()
    }
}

/// Everything needed to spawn and animate an avatar.
#[derive(TypedBuilder)]
pub(super) struct AvatarRig {
    /// The elements in depth-first order.
    pub joints: JointTable,
    /// Each element's mesh, `None` for bare joints.
    pub meshes: Vec<Option<Handle<Mesh>>>,
    /// One clip node per (animation, body group) it drives.
    pub graph: Handle<AnimationGraph>,
    /// Animations by code.
    pub clips: HashMap<String, ClipNodes>,
    /// The model's eyes, in metres from the feet centre.
    pub eye: Vec3,
}

/// An element entity of the rig.
#[derive(Clone, Copy, Component, Debug, Default)]
pub(super) struct Joint;

/// The `root` element entity at the feet, which carries the animation player.
#[derive(Clone, Copy, Component, Debug, Default)]
pub(super) struct AvatarRoot {
    /// The model's eyes, in metres from the feet centre; the root keeps them on the camera.
    pub eye: Vec3,
}

/// A joint's mesh, on its own child entity so hiding it never hides the joints below.
#[derive(Clone, Copy, Component, Debug)]
#[require(Transform, Visibility)]
pub(super) struct SkinMesh {
    /// Hidden while the camera looks out through the eyes (the neck, head and hair).
    pub hidden_in_first_person: bool,
}

/// Marks a player that already carries an avatar.
#[derive(Clone, Copy, Component, Debug, Default)]
pub(super) struct HasAvatar;

impl AvatarRig {
    /// Uploads every element mesh, converts every animation into a clip, and adds one graph
    /// node per (animation, group) that masks out every other group, so the playback layer can
    /// weigh each part of the body separately.
    pub(super) fn build(
        shape: &ShapeFile,
        meshes: &mut Assets<Mesh>,
        clips: &mut Assets<AnimationClip>,
        graphs: &mut Assets<AnimationGraph>,
    ) -> Self {
        let mut joints = JointTable::from(shape);
        let meshes = joints
            .0
            .iter_mut()
            .map(|entry| entry.mesh.take().map(|mesh| meshes.add(mesh)))
            .collect();
        let mut graph = AnimationGraph::new();
        for entry in &joints.0 {
            if let Some(group) = entry.group {
                graph.add_target_to_mask_group(entry.target, group.index());
            }
        }
        let mut by_code = HashMap::new();
        for animation in &shape.animations {
            let tracks = joints.tracks(animation);
            let mut nodes = ClipNodes {
                duration: tracks.duration,
                repeat: animation.on_animation_end == AnimationEnd::Repeat,
                groups: [None; BodyGroup::ALL.len()],
            };
            let groups = tracks.groups;
            let clip = clips.add(AnimationClip::from(tracks));
            for (slot, group) in nodes.groups.iter_mut().zip(BodyGroup::ALL) {
                if groups & group.bit() != 0 {
                    *slot = Some(graph.add_clip_with_mask(
                        Handle::clone(&clip),
                        u64::from(!group.bit()),
                        1.,
                        graph.root,
                    ));
                }
            }
            by_code.insert(animation.code.clone(), nodes);
        }
        tracing::info!(
            "built avatar rig with {} joints and {} animations",
            joints.0.len(),
            shape.animations.len()
        );
        Self::builder()
            .joints(joints)
            .meshes(meshes)
            .graph(graphs.add(graph))
            .clips(by_code)
            .eye(Vec3::from_array(shape.eye) / UNITS)
            .build()
    }

    /// The animation named `code`.
    pub(super) fn clip(&self, code: &str) -> Option<&ClipNodes> {
        self.clips.get(code)
    }

    /// Spawns the skeleton under `player` and returns the root entity. The root starts out
    /// playing `idle` in every group it drives.
    fn spawn(
        &self,
        commands: &mut Commands<'_, '_>,
        skin: &Handle<StandardMaterial>,
        player: Entity,
    ) -> Entity {
        let mut entities: Vec<Entity> = Vec::with_capacity(self.joints.0.len());
        for entry in &self.joints.0 {
            let parent = entry
                .parent
                .and_then(|p| entities.get(p).copied())
                .unwrap_or(player);
            let id = commands
                .spawn((
                    Joint,
                    Name::new(entry.name.clone()),
                    entry.target,
                    entry.rest,
                    Visibility::default(),
                    ChildOf(parent),
                ))
                .id();
            entities.push(id);
        }
        let Some(&root) = entities.first() else {
            return player;
        };
        let mut animation = AnimationPlayer::default();
        for node in self
            .clip("idle")
            .into_iter()
            .flat_map(|c| c.groups)
            .flatten()
        {
            animation.play(node).repeat();
        }
        commands.entity(root).insert((
            AvatarRoot { eye: self.eye },
            animation,
            AnimationGraphHandle(Handle::clone(&self.graph)),
            LayerBlend::default(),
        ));
        for ((entry, &entity), mesh) in
            self.joints.0.iter().zip(&entities).zip(&self.meshes)
        {
            let mut joint = commands.entity(entity);
            joint.insert(AnimatedBy(root));
            // Each hand's held item hangs from a named joint of the shape.
            match entry.name.as_str() {
                "ItemAnchor" => {
                    joint.insert(RightHandGrip);
                }
                "ItemAnchorL" => {
                    joint.insert(HandGrip(Hand::Off));
                }
                _ => {}
            }
            if let Some(share) = entry.view_pitch {
                joint.insert(PitchShare(share));
            }
            if let Some(mesh) = mesh {
                joint.with_child((
                    SkinMesh {
                        hidden_in_first_person: entry.hidden_in_first_person,
                    },
                    Mesh3d(Handle::clone(mesh)),
                    MeshMaterial3d(Handle::clone(skin)),
                ));
            }
        }
        root
    }
}

impl AvatarAssets {
    /// Requests the shape and the nearest-filtered skin once per session.
    pub(super) fn load(
        mut commands: Commands<'_, '_>,
        server: Res<'_, AssetServer>,
        mut materials: ResMut<'_, Assets<StandardMaterial>>,
    ) {
        let texture = server
            .load_builder()
            .with_settings(|settings: &mut ImageLoaderSettings| {
                settings.sampler = ImageSampler::nearest()
            })
            .load("textures/player.png");
        let skin = materials.add(StandardMaterial {
            base_color_texture: Some(texture),
            perceptual_roughness: 1.,
            // Hair ends and fringes are cut out of the layered boxes.
            alpha_mode: AlphaMode::Mask(0.5),
            ..default()
        });
        commands.insert_resource(Self {
            shape: server.load("shapes/player.shape.json"),
            skin,
            rig: None,
        });
    }

    /// Whether the rig still waits for its shape; building stops once it exists.
    pub(super) fn unbuilt(assets: Option<Res<'_, Self>>) -> bool {
        assets.is_some_and(|assets| assets.rig.is_none())
    }

    /// Builds the rig once the shape has loaded.
    pub(super) fn build(
        mut assets: ResMut<'_, Self>,
        shapes: Res<'_, Assets<PlayerShape>>,
        mut meshes: ResMut<'_, Assets<Mesh>>,
        mut clips: ResMut<'_, Assets<AnimationClip>>,
        mut graphs: ResMut<'_, Assets<AnimationGraph>>,
    ) {
        if let Some(PlayerShape(shape)) = shapes.get(&assets.shape) {
            assets.rig = Some(AvatarRig::build(
                shape,
                &mut meshes,
                &mut clips,
                &mut graphs,
            ));
        }
    }

    /// Attaches a rig to every player that has none yet, once the rig is built.
    pub(super) fn attach(
        assets: Res<'_, Self>,
        mut commands: Commands<'_, '_>,
        players: Query<'_, '_, Entity, (With<Player>, Without<HasAvatar>)>,
    ) {
        let Some(rig) = &assets.rig else {
            return;
        };
        for player in &players {
            rig.spawn(&mut commands, &assets.skin, player);
            commands.entity(player).insert(HasAvatar);
            tracing::info!("attached avatar rig to player {}", player);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::avatar::tests::{rig, rig_app, shipped};

    /// A headless app holding the shipped rig.
    fn app() -> App {
        rig_app(shipped())
    }

    /// Entities named `name` that carry a [`Joint`].
    fn joints_named(app: &mut App, name: &str) -> usize {
        let world = app.world_mut();
        world
            .query_filtered::<&Name, With<Joint>>()
            .iter(world)
            .filter(|n| n.as_str() == name)
            .count()
    }

    /// Every element becomes exactly one joint, and the grip is the `ItemAnchor` joint.
    #[test]
    fn rig_spawns_every_element_once() {
        let mut app = app();
        app.world_mut().spawn(Player);
        app.update();
        for entry in JointTable::from(&shipped()).0 {
            assert_eq!(
                joints_named(&mut app, &entry.name),
                1,
                "{}",
                entry.name
            );
        }
        let world = app.world_mut();
        assert_eq!(
            world
                .query_filtered::<&Name, With<crate::RightHandGrip>>()
                .single(world)
                .expect("exactly one right grip")
                .as_str(),
            "ItemAnchor"
        );
        let mut grips: Vec<_> = world
            .query::<(&Name, &HandGrip)>()
            .iter(world)
            .map(|(name, grip)| (name.as_str().to_owned(), grip.0))
            .collect();
        grips.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(
            grips,
            [
                ("ItemAnchor".to_owned(), Hand::Main),
                ("ItemAnchorL".to_owned(), Hand::Off)
            ]
        );
    }

    /// A new player after the old one is gone gets one rig; a frame later it still has one.
    #[test]
    fn reentering_the_world_attaches_once() {
        let mut app = app();
        let first = app.world_mut().spawn(Player).id();
        app.update();
        app.world_mut().entity_mut(first).despawn();
        app.world_mut().spawn(Player);
        app.update();
        app.update();
        let world = app.world_mut();
        let roots = world.query::<&AvatarRoot>().iter(world).count();
        let joints = world.query::<&Joint>().iter(world).count();
        assert_eq!(roots, 1);
        assert_eq!(joints, JointTable::from(&shipped()).0.len());
    }

    /// The graph has a node for every group an animation drives.
    #[test]
    fn graph_has_a_node_per_animation_group() {
        let app = app();
        let rig = rig(&app);
        let idle = rig.clip("idle").expect("idle");
        assert!(
            idle.groups.iter().all(Option::is_some),
            "idle drives every group"
        );
        // Carrying a tool poses the arm alone; the legs keep their movement.
        let ready = rig.clip("helditemready").expect("ready");
        assert!(ready.node(BodyGroup::ArmR).is_some());
        assert!(ready.node(BodyGroup::Legs).is_none());
    }
}
