//! Rigid pixel avatar and first-person hand. Neither representation participates in physics.

mod material;
mod motion;
mod pose;
mod skin;

use crate::{Player, PlayerCamera, camera::AimProjection};
use bevy::{
    image::{ImageLoaderSettings, ImageSampler},
    light::NotShadowCaster,
    mesh::MeshTag,
    prelude::*,
};
use material::{AimCutout, BodyMaterial};
pub use motion::HandSwing;
use pose::{Joint, PoseInput};
use skin::SkinPart;

/// Startup option for terrain-only captures that must exclude animated foreground geometry.
#[derive(Resource)]
pub struct HidePlayerAvatar;

/// Joint-local attachment for a held item, shared by the two right-hand representations.
#[derive(Component)]
#[require(Transform = Transform::from_xyz(0., -10. * SkinPart::PIXEL, 0.), Visibility)]
pub struct RightHandGrip;

/// Installs presentation only for render-capable apps; gameplay can run headlessly.
pub(crate) struct AvatarPlugin;

impl Plugin for AvatarPlugin {
    /// Registers one swing clock even in headless gameplay tests.
    fn build(&self, app: &mut App) {
        app.init_resource::<HandSwing>();
        if app.world().contains_resource::<Assets<StandardMaterial>>() {
            let setup = |mut commands: Commands<'_, '_>| {
                commands.init_resource::<AvatarAssets>()
            };
            app.add_plugins(MaterialPlugin::<BodyMaterial>::default())
                .add_systems(
                    Startup,
                    setup.run_if(not(resource_exists::<HidePlayerAvatar>)),
                )
                .add_systems(
                    PostUpdate,
                    AimCutout::update
                        .after(AimProjection::update)
                        .run_if(resource_changed::<AimProjection>),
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
    skin: Handle<BodyMaterial>,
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
        let base = StandardMaterial {
            base_color_texture: Some(texture),
            perceptual_roughness: 1.,
            opaque_render_method: bevy::material::OpaqueRendererMethod::Forward,
            ..default()
        };
        let skin =
            world
                .resource_mut::<Assets<BodyMaterial>>()
                .add(BodyMaterial {
                    base,
                    extension: AimCutout {},
                });
        Self { meshes, skin }
    }
}

impl AvatarAssets {
    /// Attaches the world rig to the feet and the view arm to the lens exactly once at spawn.
    fn attach(
        assets: Res<'_, Self>,
        aim: Res<'_, AimProjection>,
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
                MeshTag::new(AimCutout::tag(*aim)),
                MeshMaterial3d(assets.skin.clone()),
                Transform::from_xyz(x * pixel, y * pixel, 0.),
                ChildOf(root),
            ));
            if joint == Joint::ArmRight {
                part.with_child(RightHandGrip);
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
            .with_child(RightHandGrip);
        tracing::info!("attached avatar rig to player {}", *player);
    }
}
