//! Articulated pixel avatar and first-person forearm. Neither representation participates in physics.

mod held;
mod motion;
mod pose;
mod rig;
mod skin;

use crate::{Player, PlayerCamera};
use bevy::{
    image::{ImageLoaderSettings, ImageSampler},
    light::NotShadowCaster,
    prelude::*,
};
pub use held::HeldModel;
pub use motion::HandSwing;
use pose::PoseInput;
use rig::{Joint, Side};
use skin::SkinPart;

/// Startup option for terrain-only captures that must exclude animated foreground geometry.
#[derive(Resource)]
pub struct HidePlayerAvatar;

/// Joint-local attachment for a held item; the variant names the hand it belongs to.
#[derive(Component, Clone, Copy, Debug, Eq, PartialEq)]
#[require(Transform = Transform::from_translation(RightHandGrip::OFFSET), Visibility)]
pub enum RightHandGrip {
    /// The view arm drawn in front of the first-person lens.
    FirstPerson,
    /// The avatar's right arm, seen from the rear camera.
    ThirdPerson,
}

impl RightHandGrip {
    /// The grip sits in the middle of the fist, below the wrist joint.
    const OFFSET: Vec3 = Vec3::new(0., -2. * SkinPart::TEXEL, 0.);
}

/// Installs presentation only for render-capable apps; gameplay can run headlessly.
pub(crate) struct AvatarPlugin;

impl Plugin for AvatarPlugin {
    /// Registers one swing clock even in headless gameplay tests.
    fn build(&self, app: &mut App) {
        app.init_resource::<HandSwing>().add_systems(
            Update,
            HeldModel::follow
                .after(crate::PlayerSet::Interact)
                .run_if(in_state(voxel_assets::GameState::InGame))
                .run_if(resource_exists::<voxel_render::VoxelMaterials>)
                .run_if(resource_exists::<Assets<Mesh>>)
                .run_if(resource_exists::<voxel_assets::Items>)
                // Rebuilding is rare; skipping idle frames also frees the mesh assets it borrows.
                .run_if(
                    resource_changed::<crate::Inventory>
                        .or_eager(resource_changed::<crate::HotbarSelection>)
                        .or_eager(
                            resource_exists_and_changed::<voxel_assets::Items>,
                        )
                        .or_eager(any_match_filter::<Added<RightHandGrip>>),
                ),
        );
        if app.world().contains_resource::<Assets<StandardMaterial>>() {
            let setup = |mut commands: Commands<'_, '_>| {
                commands.init_resource::<AvatarAssets>()
            };
            app.add_systems(
                Startup,
                setup.run_if(not(resource_exists::<HidePlayerAvatar>)),
            )
            .add_systems(
                Update,
                (
                    AvatarAssets::attach.after(Player::spawn),
                    PoseInput::animate.after(crate::PlayerSet::Interact),
                )
                    .chain()
                    .run_if(in_state(voxel_assets::GameState::InGame))
                    .run_if(resource_exists::<AvatarAssets>),
            );
        }
    }
}

/// Shared assets live for the game session, independently of perspectives and player spawns.
#[derive(Resource)]
struct AvatarAssets {
    meshes: [Handle<Mesh>; SkinPart::ALL.len()],
    skin: Handle<StandardMaterial>,
}

impl FromWorld for AvatarAssets {
    /// Uploads the joint-local part shapes and requests the nearest-filtered atlas once.
    fn from_world(world: &mut World) -> Self {
        let mut meshes = world.resource_mut::<Assets<Mesh>>();
        let meshes = SkinPart::ALL.map(|part| meshes.add(part.mesh()));
        let texture = world
            .resource::<AssetServer>()
            .load_builder()
            .with_settings(|settings: &mut ImageLoaderSettings| {
                settings.sampler = ImageSampler::nearest()
            })
            .load("textures/player.png");
        let skin = world.resource_mut::<Assets<StandardMaterial>>().add(
            StandardMaterial {
                base_color_texture: Some(texture),
                perceptual_roughness: 1.,
                // Hair ends and fringes are cut out of the layered boxes.
                alpha_mode: AlphaMode::Mask(0.5),
                ..default()
            },
        );
        Self { meshes, skin }
    }
}

impl AvatarAssets {
    /// The view arm's scale: it is drawn a few centimetres from the lens.
    const VIEW_SCALE: f32 = 0.38;

    /// Item display poses assume a view hand scaled by 0.23; the grip undoes the difference.
    const VIEW_GRIP: f32 = 0.23 / Self::VIEW_SCALE;

    /// Attaches the world rig to the feet and the view arm to the lens exactly once at spawn.
    fn attach(
        assets: Res<'_, Self>,
        mut commands: Commands<'_, '_>,
        player: Single<'_, '_, Entity, Added<Player>>,
        camera: Single<'_, '_, Entity, With<PlayerCamera>>,
    ) {
        let root = commands
            .spawn((
                Joint::Root,
                Name::new("Player model"),
                Transform::default(),
                Visibility::Hidden,
                ChildOf(*player),
            ))
            .id();
        assets.limbs(&mut commands, Joint::Root, root);
        assets.limb(&mut commands, Joint::ViewForearm, *camera);
        tracing::info!("attached avatar rig to player {}", *player);
    }

    /// Spawns `joint` with its mesh under `parent`, then everything hanging from it.
    fn limb(
        &self,
        commands: &mut Commands<'_, '_>,
        joint: Joint,
        parent: Entity,
    ) {
        let mut entity = commands.spawn((
            joint,
            Transform::from_translation(joint.anchor()),
            ChildOf(parent),
        ));
        if let Some(mesh) =
            joint.part().and_then(|part| self.meshes.get(part.index()))
        {
            entity.insert((
                Mesh3d(mesh.clone()),
                MeshMaterial3d(self.skin.clone()),
            ));
        }
        match joint {
            Joint::Hand(Side::Right) => {
                entity.with_child(RightHandGrip::ThirdPerson);
            }
            // The view arm is drawn close to the lens; its shadow would cover the screen.
            Joint::ViewHand => {
                let grip = Transform::from_translation(RightHandGrip::OFFSET)
                    .with_scale(Vec3::splat(Self::VIEW_GRIP));
                entity
                    .insert(NotShadowCaster)
                    .with_child((RightHandGrip::FirstPerson, grip));
            }
            // Posed by the animation each frame; shown only in first person.
            Joint::ViewForearm => {
                entity.insert((
                    NotShadowCaster,
                    Transform::from_scale(Vec3::splat(Self::VIEW_SCALE)),
                    Visibility::Hidden,
                ));
            }
            _ => {}
        }
        let id = entity.id();
        self.limbs(commands, joint, id);
    }

    /// Spawns the joints hanging from `joint`, whose entity is `id`.
    fn limbs(&self, commands: &mut Commands<'_, '_>, joint: Joint, id: Entity) {
        for &child in joint.children() {
            self.limb(commands, child, id);
        }
    }
}
