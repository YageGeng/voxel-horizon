//! The player avatar: a Yes Steve Model pack (`assets/ysm/default`) skinned onto a bone
//! hierarchy and animated by YSM's controllers. The rear camera sees the whole body; first
//! person sees only the pack's arm model. It never takes part in physics.

mod assets;
mod context;
mod first_person;
mod held;
mod library;
mod motion;
mod rig;
mod roulette;
mod screen;
mod sound;
mod state;

use bevy::asset::AssetPlugin;
use bevy::prelude::*;
use bevy::ui_render::UiMaterialPlugin;

use crate::Player;
use assets::AvatarAssets;
use first_person::FirstPersonArms;
pub use held::HeldModel;
pub use library::AvatarLibrary;
pub(crate) use motion::Gestures;
pub use motion::{Gesture, HandGesture, HandSwing};
pub use rig::AvatarRoot;
pub use roulette::ExtraLock;
use roulette::{RouletteScreen, RouletteWheelMaterial};
use screen::AvatarScreen;
pub(crate) use screen::OpenAvatarScreen;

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
#[derive(Component, Clone, Copy, Debug)]
pub struct FirstPersonGrip;

/// Installs presentation only for render-capable apps; gameplay can run headlessly.
pub(crate) struct AvatarPlugin;

impl Plugin for AvatarPlugin {
    /// Registers the hand's swing and gesture clocks and the held model even in headless
    /// gameplay tests; the model, its animation and its view need a renderer.
    fn build(&self, app: &mut App) {
        // UiMaterialPlugin loads Bevy's shared UI shader as soon as it builds.
        if app.is_plugin_added::<AssetPlugin>()
            && app.world().contains_resource::<Assets<Shader>>()
        {
            app.add_plugins(
                UiMaterialPlugin::<RouletteWheelMaterial>::default(),
            );
        }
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
            // The game replaces this with one over the player's model folder.
            // Click observers read the rig in every app, even one that hides the avatar.
            app.insert_resource(AvatarAssets { rig: None })
                .insert_resource(AvatarLibrary::new(None))
                .add_systems(
                    Startup,
                    AvatarLibrary::start
                        .run_if(not(resource_exists::<HidePlayerAvatar>)),
                )
                .init_resource::<ExtraLock>()
                .add_observer(RouletteScreen::activate)
                .add_observer(RouletteScreen::slide)
                .add_observer(AvatarScreen::open)
                .add_observer(AvatarScreen::activate)
                .add_observer(AvatarScreen::click)
                .add_systems(
                    Update,
                    (
                        AvatarScreen::hotkey
                            .in_set(crate::PlayerSet::Input)
                            .run_if(crate::menu::InventoryMenu::gameplay),
                        AvatarScreen::restore_view,
                        RouletteScreen::hotkey.in_set(crate::PlayerSet::Input),
                        RouletteScreen::lock_hotkey
                            .in_set(crate::PlayerSet::Input)
                            .run_if(crate::menu::InventoryMenu::gameplay),
                        RouletteScreen::close_on_swap
                            .run_if(any_match_filter::<Added<AvatarRoot>>),
                        (
                            RouletteScreen::rebuild.run_if(
                                any_match_filter::<Changed<RouletteScreen>>
                                    .or_eager(RouletteScreen::locale_changed),
                            ),
                            RouletteScreen::sync,
                        )
                            .chain()
                            .run_if(any_with_component::<RouletteScreen>),
                        AvatarScreen::rebuild
                            .after(AvatarLibrary::listed)
                            .run_if(any_with_component::<screen::AvatarBody>)
                            .run_if(
                                resource_changed::<AvatarLibrary>
                                    .or_eager(resource_changed::<AvatarAssets>)
                                    .or_eager(
                                        resource_changed::<
                                            voxel_assets::Translations,
                                        >,
                                    )
                                    .or_eager(
                                        // The screen checks which settings affect its rows or details.
                                        resource_changed::<crate::GameSettings>,
                                    )
                                    .or_eager(
                                        any_match_filter::<
                                            Added<screen::AvatarBody>,
                                        >,
                                    ),
                            ),
                    )
                        .run_if(in_state(voxel_assets::GameState::InGame)),
                )
                .add_systems(
                    Update,
                    (
                        AvatarLibrary::sync_locale.run_if(
                            resource_exists_and_changed::<crate::GameSettings>
                                .or_eager(
                                    resource_exists_and_changed::<
                                        voxel_assets::Translations,
                                    >,
                                ),
                        ),
                        AvatarLibrary::listed.run_if(AvatarLibrary::listing),
                        // Borrows the asset stores only while a model loads.
                        AvatarLibrary::finish.run_if(AvatarLibrary::busy),
                        AvatarAssets::attach.after(Player::spawn),
                        AvatarRoot::animate.after(crate::PlayerSet::Interact),
                        sound::AvatarSounds::dispatch,
                        FirstPersonArms::follow,
                    )
                        .chain()
                        .run_if(in_state(voxel_assets::GameState::InGame)),
                );
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::Arc;

    use super::*;
    use assets::RigStores;
    use bevy::ecs::system::RunSystemOnce;
    use bevy::mesh::skinning::SkinnedMeshInverseBindposes;
    use bevy::state::app::StatesPlugin;
    use library::LoadedPack;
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
        .init_resource::<ExtraLock>()
        .init_resource::<PlayerView>()
        .init_resource::<CameraMode>()
        // Fixed frames, so blends finish in a known number of updates.
        .insert_resource(bevy::time::TimeUpdateStrategy::ManualDuration(
            std::time::Duration::from_secs_f64(1. / 60.),
        ));
        let pack = Arc::new(pack);
        let rig = app
            .world_mut()
            .run_system_once(move |mut stores: RigStores<'_>| {
                let loaded = LoadedPack {
                    sounds: default(),
                    pack: Arc::clone(&pack),
                    textures: Vec::new(),
                };
                stores.rig("default".to_owned(), loaded, "")
            })
            .expect("uploads");
        app.world_mut()
            .insert_resource(AvatarAssets { rig: Some(rig) });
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
            .init_resource::<crate::ViewToRestore>()
            .init_resource::<crate::CameraMode>()
            .init_resource::<crate::menu::InventoryMenu>()
            .init_resource::<crate::GameSettings>()
            .init_resource::<voxel_assets::Translations>()
            .init_resource::<ButtonInput<KeyCode>>()
            .insert_resource(HidePlayerAvatar)
            .insert_state(voxel_assets::GameState::InGame)
            .add_plugins(AvatarPlugin);
        app.update();
        // Clicks reach the model screen's and the roulette's observers in every app.
        let entity = app.world_mut().spawn_empty().id();
        app.world_mut()
            .trigger(bevy::ui_widgets::Activate { entity });
        app.update();
        let assets = app.world().get_resource::<AvatarAssets>();
        assert!(assets.is_none_or(|assets| assets.rig.is_none()));
    }
}
