//! Rigid pixel avatar and first-person hand. Neither representation participates in physics.

mod held;
mod motion;
mod pose;
mod skin;

use crate::{Player, PlayerCamera};
use bevy::{
    image::{ImageLoaderSettings, ImageSampler},
    light::NotShadowCaster,
    prelude::*,
};
pub use held::HeldModel;
pub use motion::HandSwing;
use pose::{Joint, PoseInput};
use skin::SkinPart;

/// Startup option for terrain-only captures that must exclude animated foreground geometry.
#[derive(Resource)]
pub struct HidePlayerAvatar;

/// Joint-local attachment for a held item; the variant names the hand it belongs to.
#[derive(Component, Clone, Copy, Debug, Eq, PartialEq)]
#[require(Transform = Transform::from_xyz(0., -10. * SkinPart::PIXEL, 0.), Visibility)]
pub enum RightHandGrip {
    /// The view arm drawn in front of the first-person lens.
    FirstPerson,
    /// The avatar's right arm, seen from the rear camera.
    ThirdPerson,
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
    meshes: [Handle<Mesh>; 4],
    skin: Handle<StandardMaterial>,
}

impl FromWorld for AvatarAssets {
    /// Uploads the four joint-local shapes and requests the original nearest-filtered atlas once.
    fn from_world(world: &mut World) -> Self {
        let mut meshes = world.resource_mut::<Assets<Mesh>>();
        let meshes = [
            SkinPart::Head,
            SkinPart::Shirt,
            SkinPart::Sleeve,
            SkinPart::Trousers,
        ]
        .map(|part| meshes.add(part.mesh()));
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
                ..default()
            },
        );
        Self { meshes, skin }
    }
}

impl AvatarAssets {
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
        let pixel = SkinPart::PIXEL;
        let [head, shirt, sleeve, trousers] = &assets.meshes;
        for (joint, mesh, x, y) in [
            (Joint::Head, head, 0., 24.),
            (Joint::Torso, shirt, 0., 24.),
            (Joint::ArmRight, sleeve, 6., 24.),
            (Joint::ArmLeft, sleeve, -6., 24.),
            (Joint::LegRight, trousers, 2., 12.),
            (Joint::LegLeft, trousers, -2., 12.),
        ] {
            let mut part = commands.spawn((
                joint,
                Mesh3d(mesh.clone()),
                MeshMaterial3d(assets.skin.clone()),
                Transform::from_xyz(x * pixel, y * pixel, 0.),
                ChildOf(root),
            ));
            if joint == Joint::ArmRight {
                part.with_child(RightHandGrip::ThirdPerson);
            }
        }
        commands
            .spawn((
                Joint::HandView,
                NotShadowCaster,
                Mesh3d(sleeve.clone()),
                MeshMaterial3d(assets.skin.clone()),
                Transform::from_scale(Vec3::splat(0.23)),
                ChildOf(*camera),
            ))
            .with_child(RightHandGrip::FirstPerson);
        tracing::info!("attached avatar rig to player {}", *player);
    }
}
