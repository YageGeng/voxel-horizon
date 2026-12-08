//! The player avatar: one keyframed rig loaded from `shapes/player.shape.json`. The rear camera
//! sees it whole and first person sees the same body from its eyes, without the head. It never
//! takes part in physics.

mod clip;
mod held;
mod motion;
mod playback;
mod rig;
mod shape;
mod state;
mod view;

use crate::Player;
use bevy::prelude::*;
pub use held::HeldModel;
pub(crate) use motion::Gestures;
pub use motion::{Gesture, HandGesture, HandSwing};
use playback::PlaybackInput;
use rig::{AvatarAssets, AvatarRoot, SkinMesh};
pub(crate) use state::Action;

/// Another system's hold on the arms, such as knapping: an action that takes both arms over
/// every other, and whether the off hand's item gives way to something else held there.
#[derive(Clone, Copy, Debug, Default, PartialEq, Resource)]
pub(crate) struct ArmsOverride {
    /// The action and phase both arms play instead of their own.
    pub(crate) action: Option<Action>,
    /// Whether the off hand shows no item model.
    pub(crate) hide_off_hand: bool,
}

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

/// A fist's attachment point for a held item: the rig's `ItemAnchor` joint for the main
/// hand and `ItemAnchorL` for the off hand.
#[derive(Component, Clone, Copy, Debug, Eq, PartialEq)]
#[require(Transform, Visibility)]
pub struct HandGrip(pub Hand);

/// The main hand's item anchor. Spawning this marker also provides its handed grip.
#[derive(Component, Clone, Copy, Debug, Default, Eq, PartialEq)]
#[require(HandGrip(Hand::Main))]
pub struct RightHandGrip;

/// Installs presentation only for render-capable apps; gameplay can run headlessly.
pub(crate) struct AvatarPlugin;

impl Plugin for AvatarPlugin {
    /// Registers the hand's swing and gesture clocks and the held model even in headless
    /// gameplay tests; the rig, its animation and its view need a renderer.
    fn build(&self, app: &mut App) {
        app.init_resource::<HandSwing>()
            .init_resource::<ArmsOverride>()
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
                            .or_eager(resource_changed::<ArmsOverride>),
                    ),
            );
        if app.world().contains_resource::<Assets<StandardMaterial>>() {
            app.init_asset::<shape::PlayerShape>()
                .register_asset_loader(shape::ShapeLoader)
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
                        SkinMesh::follow_view,
                        PlaybackInput::drive.after(crate::PlayerSet::Interact),
                    )
                        .chain()
                        .run_if(in_state(voxel_assets::GameState::InGame))
                        .run_if(resource_exists::<AvatarAssets>),
                )
                // The view pitch goes on top of the animated pose, before transforms propagate.
                .add_systems(
                    PostUpdate,
                    AvatarRoot::look
                        .after(bevy::app::AnimationSystems)
                        .before(bevy::transform::TransformSystems::Propagate)
                        .run_if(in_state(voxel_assets::GameState::InGame))
                        .run_if(resource_exists::<AvatarAssets>),
                );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::ecs::system::RunSystemOnce;
    use bevy::state::app::StatesPlugin;
    use rig::AvatarRig;
    use shape::{
        AnimationFile, ElementFrameFile, KeyframeFile, PlayerShape, ShapeFile,
    };
    use std::collections::BTreeMap;

    /// The shipped shape file.
    pub(super) fn shipped() -> ShapeFile {
        serde_json::from_str(include_str!(
            "../../../../assets/shapes/player.shape.json"
        ))
        .expect("shape")
    }

    /// A headless app whose rig is built from `shape` by the real build system and attached
    /// to every player spawned later.
    pub(super) fn rig_app(shape: ShapeFile) -> App {
        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            AssetPlugin::default(),
            bevy::animation::AnimationPlugin,
            bevy::transform::TransformPlugin,
        ))
        .init_asset::<Mesh>()
        .init_asset::<StandardMaterial>()
        .init_asset::<PlayerShape>();
        let world = app.world_mut();
        let shape = world
            .resource_mut::<Assets<PlayerShape>>()
            .add(PlayerShape(shape));
        world.insert_resource(AvatarAssets {
            shape,
            skin: Handle::default(),
            rig: None,
        });
        world
            .run_system_once(AvatarAssets::build)
            .expect("build runs");
        app.add_systems(Update, AvatarAssets::attach);
        app
    }

    /// An animation that turns each of `joints` a little at frame 0.
    pub(super) fn touching(code: &str, joints: &[&str]) -> AnimationFile {
        AnimationFile::builder()
            .code(code.into())
            .quantity_frames(30)
            .keyframes(vec![KeyframeFile {
                frame: 0.,
                elements: joints
                    .iter()
                    .map(|j| {
                        (
                            (*j).to_owned(),
                            ElementFrameFile::builder()
                                .rotation_x(Some(1.))
                                .build(),
                        )
                    })
                    .collect::<BTreeMap<_, _>>(),
            }])
            .build()
    }

    /// The rig built in `app`.
    pub(super) fn rig(app: &App) -> &AvatarRig {
        app.world()
            .resource::<AvatarAssets>()
            .rig
            .as_ref()
            .expect("rig built")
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
