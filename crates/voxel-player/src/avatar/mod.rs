//! The player avatar: a Yes Steve Model pack (`assets/ysm/default`) skinned onto a bone
//! hierarchy and animated by YSM's controllers. The rear camera sees the whole body; first
//! person sees only the pack's arm model. It never takes part in physics.

mod assets;
mod context;
mod first_person;
mod held;
mod motion;
mod rig;
mod state;

use bevy::prelude::*;

use crate::Player;
use assets::{AvatarAssets, YsmLoader, YsmPackAsset};
use first_person::FirstPersonArms;
pub use held::HeldModel;
pub(crate) use motion::Gestures;
pub use motion::{Gesture, HandGesture, HandSwing};
use rig::AvatarRoot;

/// The arms' knapping action, which takes both hands over every other action.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum KnapArms {
    /// Holding the core and the hammerstone ready.
    Ready,
    /// A blow (strike or recoil), `phase` from 0 to 1.
    Blow {
        /// How far through the blow.
        phase: f32,
    },
}

/// Another system's hold on the arms, such as knapping. It changes every frame of a blow,
/// so held models do not watch it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Resource)]
pub(crate) struct ArmsOverride(pub(crate) Option<KnapArms>);

/// Whether something else, such as a flake being knapped, takes the off hand's place, so its
/// item model gives way.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Resource)]
pub(crate) struct OffHandTaken(pub(crate) bool);

/// Startup option for terrain-only captures that must exclude animated foreground geometry.
#[derive(Resource)]
pub struct HidePlayerAvatar;

/// Which of the player's hands does something.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Hand {
    /// The right hand, holding the selected hotbar slot.
    Main,
    /// The left hand, holding the off-hand slot.
    Off,
}

/// A hand's attachment point for a held item: the model's `RightHandLocator` for the main
/// hand and `LeftHandLocator` for the off hand.
#[derive(Component, Clone, Copy, Debug, Eq, PartialEq)]
#[require(Transform, Visibility)]
pub struct HandGrip(pub Hand);

/// Marks a [`HandGrip`] of the first-person arms, whose items take their first-person pose.
#[derive(Component, Clone, Copy, Debug, Default)]
pub struct FirstPersonGrip;

/// Installs presentation only for render-capable apps; gameplay can run headlessly.
pub(crate) struct AvatarPlugin;

impl Plugin for AvatarPlugin {
    /// Registers the hand's swing and gesture clocks and the held model even in headless
    /// gameplay tests; the model, its animation and its view need a renderer.
    fn build(&self, app: &mut App) {
        app.init_resource::<HandSwing>()
            .init_resource::<ArmsOverride>()
            .init_resource::<OffHandTaken>()
            .init_resource::<HandGesture>()
            .add_systems(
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
                            .or_eager(
                                resource_changed::<crate::HotbarSelection>,
                            )
                            .or_eager(
                                resource_exists_and_changed::<
                                    voxel_assets::Items,
                                >,
                            )
                            .or_eager(any_match_filter::<Added<HandGrip>>)
                            .or_eager(resource_changed::<OffHandTaken>),
                    ),
            );
        if app.world().contains_resource::<Assets<StandardMaterial>>() {
            app.init_asset::<YsmPackAsset>()
                .register_asset_loader(YsmLoader)
                .add_systems(
                    Startup,
                    AvatarAssets::load
                        .run_if(not(resource_exists::<HidePlayerAvatar>)),
                )
                .add_systems(
                    Update,
                    (
                        // Building stops once the rig exists, freeing the asset stores it borrows.
                        AvatarAssets::build.run_if(AvatarAssets::unbuilt),
                        AvatarAssets::attach.after(Player::spawn),
                        AvatarRoot::animate.after(crate::PlayerSet::Interact),
                        FirstPersonArms::follow,
                    )
                        .chain()
                        .run_if(in_state(voxel_assets::GameState::InGame))
                        .run_if(resource_exists::<AvatarAssets>),
                );
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::Arc;

    use super::*;
    use assets::AvatarRig;
    use bevy::mesh::skinning::SkinnedMeshInverseBindposes;
    use bevy::state::app::StatesPlugin;
    use voxel_ysm::pack::Pack;

    use crate::{CameraMode, HotbarSelection, Inventory, Look, PlayerView};

    /// A headless app holding the shipped rig, attaching it to players and animating them.
    pub(super) fn rig_app() -> App {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../assets/ysm/default");
        let (pack, _) = Pack::read_dir(&root).expect("shipped pack");
        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            AssetPlugin::default(),
            bevy::transform::TransformPlugin,
        ))
        .init_asset::<Mesh>()
        .init_asset::<Image>()
        .init_asset::<StandardMaterial>()
        .init_asset::<SkinnedMeshInverseBindposes>()
        .init_resource::<Inventory>()
        .init_resource::<HotbarSelection>()
        .init_resource::<HandSwing>()
        .init_resource::<HandGesture>()
        .init_resource::<ArmsOverride>()
        .init_resource::<PlayerView>()
        .init_resource::<CameraMode>()
        // Fixed frames, so blends finish in a known number of updates.
        .insert_resource(bevy::time::TimeUpdateStrategy::ManualDuration(
            std::time::Duration::from_secs_f64(1. / 60.),
        ));
        let world = app.world_mut();
        let rig = world.resource_scope(|world, mut meshes: Mut<'_, Assets<Mesh>>| {
            world.resource_scope(|world, mut materials: Mut<'_, Assets<StandardMaterial>>| {
                let mut bindposes =
                    world.resource_mut::<Assets<SkinnedMeshInverseBindposes>>();
                AvatarRig::new(
                    Arc::new(pack),
                    Handle::default(),
                    &mut meshes,
                    &mut materials,
                    &mut bindposes,
                )
            })
        });
        world.insert_resource(AvatarAssets {
            pack: Handle::default(),
            rig: Some(rig),
        });
        app.add_systems(
            Update,
            (
                AvatarAssets::attach,
                AvatarRoot::animate,
                FirstPersonArms::follow,
            )
                .chain(),
        );
        app
    }

    /// Spawns a player looking `look`, as the game would.
    pub(super) fn spawn_player(app: &mut App, look: Look) -> Entity {
        let player = app
            .world_mut()
            .spawn((Player, look, Transform::default(), Visibility::default()))
            .id();
        app.world_mut().spawn((
            crate::PlayerCamera,
            Transform::from_xyz(0., Player::EYE_HEIGHT, 0.),
            ChildOf(player),
        ));
        player
    }

    /// Terrain captures hide the avatar; the plugin must then run without its assets.
    #[test]
    fn hidden_avatar_runs_without_assets() {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, StatesPlugin, AssetPlugin::default()))
            .init_asset::<Mesh>()
            .init_asset::<StandardMaterial>()
            // The player plugin always provides these beside the avatar.
            .init_resource::<crate::Inventory>()
            .init_resource::<crate::HotbarSelection>()
            .init_resource::<crate::PlayerView>()
            .init_resource::<crate::CameraMode>()
            .insert_resource(HidePlayerAvatar)
            .insert_state(voxel_assets::GameState::InGame)
            .add_plugins(AvatarPlugin);
        app.update();
        app.update();
        assert!(!app.world().contains_resource::<AvatarAssets>());
    }
}
