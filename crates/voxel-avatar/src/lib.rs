//! The player avatar: a Yes Steve Model pack (`assets/ysm/default`) skinned onto a bone
//! hierarchy and animated by YSM's controllers. The rear camera sees the whole body; first
//! person sees only the pack's arm model. It never takes part in physics.

mod assets;
mod context;
mod first_person;
mod held;
mod library;
mod rig;
mod roulette;
mod screen;
mod sound;
mod state;
// Built-in animals do not participate in wearable model selection or first-person hiding.
mod wildlife;
pub use wildlife::{WildlifeAnimation, WildlifeRig};

use bevy::asset::AssetPlugin;
use bevy::prelude::*;
use bevy::ui_render::UiMaterialPlugin;
use voxel_assets::{Items, Translations};
use voxel_core::GameState;
use voxel_player::{
    Hand, HotbarSelection, Inventory, InventoryMenu, LocalPlayer, Player,
    PlayerSet, PlayerSpawnSet,
};
use voxel_render::VoxelMaterials;
use voxel_ui::{AvatarSettings, GameSettings};

use assets::AvatarAssets;
use first_person::FirstPersonArms;
pub use held::HeldModel;
pub use library::AvatarLibrary;
pub use rig::AvatarRoot;
use rig::HasAvatar;
pub use roulette::ExtraLock;
use roulette::{RouletteScreen, RouletteWheelMaterial};
use screen::AvatarScreen;

/// Player changes that can require loading a rig or updating a worn avatar.
type AvatarNeedsUpdate = (
    With<Player>,
    Or<(Added<Player>, Changed<AvatarAppearance>, Without<HasAvatar>)>,
);

/// Startup option for terrain-only captures that must exclude animated foreground geometry.
#[derive(Resource)]
pub struct HidePlayerAvatar;

/// The model and texture requested by one player.
#[derive(Clone, Component, Debug, Eq, PartialEq)]
pub struct AvatarAppearance {
    /// Model id in the library.
    pub model: String,
    /// Texture name (file stem), or empty for the model's default.
    pub texture: String,
}

impl Default for AvatarAppearance {
    /// Requests the built-in model with its default texture.
    fn default() -> Self {
        Self {
            model: AvatarSettings::BUILTIN.to_owned(),
            texture: String::new(),
        }
    }
}

impl From<&AvatarSettings> for AvatarAppearance {
    /// Copies the saved appearance for the local player.
    fn from(settings: &AvatarSettings) -> Self {
        Self {
            model: settings.model.clone(),
            texture: settings.texture.clone(),
        }
    }
}

/// Marks the local player's body and first-person arms.
#[derive(Clone, Copy, Component, Debug, Default, Eq, PartialEq)]
pub struct LocalAvatar;

/// Remote playback anchor in the receiving client's real-time clock.
#[derive(Component, Debug, PartialEq)]
pub struct RemoteAvatarClip {
    pub name: Option<String>,
    pub received: std::time::Duration,
    pub age: std::time::Duration,
}

/// Public controller variables belonging to one named model.
#[derive(Component, Debug, PartialEq)]
pub struct AvatarConfigValues(pub String, pub Vec<(String, f32)>);

/// Identifies the player who wears a body, first-person arms or hand grip.
#[derive(Clone, Copy, Component, Debug, Eq, PartialEq)]
pub(crate) struct AvatarOwner(pub Entity);

/// A hand's attachment point for a held item: the model's `RightHandLocator` for the main
/// hand and `LeftHandLocator` for the off hand.
#[derive(Component, Clone, Copy, Debug, Eq, PartialEq)]
#[require(Transform, Visibility)]
pub struct HandGrip(pub Hand);

/// Marks a [`HandGrip`] of the first-person arms, whose items take their first-person pose.
#[derive(Component, Clone, Copy, Debug)]
pub struct FirstPersonGrip;

/// Adds avatar presentation to an app with [`voxel_player::VoxelPlayerPlugin`].
/// Asset-backed models and menus require material stores.
pub struct AvatarPlugin;

impl Plugin for AvatarPlugin {
    /// Registers held-item rendering and, when material stores exist, the rig and its menus.
    fn build(&self, app: &mut App) {
        // UiMaterialPlugin loads Bevy's shared UI shader as soon as it builds.
        if app.is_plugin_added::<AssetPlugin>()
            && app.world().contains_resource::<Assets<Shader>>()
        {
            app.add_plugins(
                UiMaterialPlugin::<RouletteWheelMaterial>::default(),
            );
        }
        app.add_systems(
            Update,
            HeldModel::follow
                .after(PlayerSet::Interact)
                .run_if(in_state(GameState::InGame))
                .run_if(resource_exists::<VoxelMaterials>)
                .run_if(resource_exists::<Assets<Mesh>>)
                .run_if(resource_exists::<Items>)
                // Skip idle frames so the held renderer only borrows mesh assets for rebuilds.
                .run_if(
                    any_match_filter::<(With<voxel_player::Player>, Or<(Changed<Inventory>, Changed<HotbarSelection>)>)>
                        .or_eager(resource_exists_and_changed::<Items>)
                        .or_eager(any_match_filter::<Added<HandGrip>>),
                ),
        );
        if app.world().contains_resource::<Assets<StandardMaterial>>() {
            // The game replaces this with one over the player's model folder.
            // Click observers read the rig in every app, even one that hides the avatar.
            app.add_plugins(wildlife::WildlifePlugin);
            app.init_resource::<AvatarAssets>()
                .insert_resource(AvatarLibrary::new(None))
                .add_systems(
                    Startup,
                    AvatarLibrary::start
                        .run_if(not(resource_exists::<HidePlayerAvatar>)),
                )
                .add_observer(RouletteScreen::activate)
                .add_observer(RouletteScreen::slide)
                .add_observer(AvatarScreen::open)
                .add_observer(AvatarScreen::activate)
                .add_observer(AvatarScreen::click)
                .add_systems(
                    Update,
                    (
                        AvatarScreen::hotkey
                            .in_set(PlayerSet::Input)
                            .run_if(InventoryMenu::gameplay),
                        AvatarScreen::restore_view,
                        RouletteScreen::hotkey.in_set(PlayerSet::Input),
                        RouletteScreen::lock_hotkey
                            .in_set(PlayerSet::Input)
                            .run_if(InventoryMenu::gameplay),
                        RouletteScreen::close_on_swap
                            .after(AvatarAssets::attach)
                            .run_if(
                                any_match_filter::<(
                                    Added<AvatarRoot>,
                                    With<LocalAvatar>,
                                )>,
                            ),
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
                            .after(AvatarAssets::attach)
                            .run_if(any_with_component::<screen::AvatarBody>)
                            .run_if(
                                resource_changed::<AvatarLibrary>
                                    .or_eager(resource_changed::<AvatarAssets>)
                                    .or_eager(resource_changed::<Translations>)
                                    .or_eager(resource_changed::<GameSettings>)
                                    .or_eager(
                                        any_match_filter::<
                                            Added<screen::AvatarBody>,
                                        >,
                                    )
                                    .or_eager(
                                        any_match_filter::<(
                                            With<LocalPlayer>,
                                            Changed<HasAvatar>,
                                        )>,
                                    ),
                            ),
                    )
                        .run_if(in_state(GameState::InGame)),
                )
                .add_systems(
                    Update,
                    (
                        AvatarLibrary::sync_locale.run_if(
                            resource_exists_and_changed::<GameSettings>
                                .or_eager(
                                    resource_exists_and_changed::<Translations>,
                                ),
                        ),
                        AvatarLibrary::listed.run_if(AvatarLibrary::listing),
                        // Borrows the asset stores only while a model loads.
                        AvatarLibrary::finish.run_if(AvatarLibrary::busy),
                        AvatarAppearance::sync_local
                            .after(PlayerSpawnSet)
                            .run_if(
                                resource_exists_and_changed::<GameSettings>
                                    .or_eager(
                                        any_match_filter::<(
                                            With<LocalPlayer>,
                                            Or<(
                                                Added<LocalPlayer>,
                                                Without<AvatarAppearance>,
                                            )>,
                                        )>,
                                    ),
                            ),
                        AvatarLibrary::load_appearances.run_if(
                            not(resource_exists::<HidePlayerAvatar>).and_then(
                                resource_changed::<AvatarLibrary>
                                    .or_eager(resource_changed::<AvatarAssets>)
                                    .or_eager(
                                        any_match_filter::<AvatarNeedsUpdate>,
                                    ),
                            ),
                        ),
                        AvatarAssets::attach.run_if(
                            AvatarAssets::has_rigs.and_then(
                                resource_changed::<AvatarAssets>.or_eager(
                                    any_match_filter::<AvatarNeedsUpdate>,
                                ),
                            ),
                        ),
                        AvatarRoot::sync_remote,
                        AvatarRoot::animate.after(PlayerSet::Interact),
                        sound::AvatarSounds::dispatch,
                        FirstPersonArms::follow,
                    )
                        .chain()
                        .run_if(in_state(GameState::InGame)),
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

    use voxel_player::{
        CameraMode, LocalPlayer, Look, Player, PlayerCamera, PlayerView,
        ViewToRestore,
    };

    /// A headless app holding the shipped rig, attaching it to players and animating them.
    pub(super) fn rig_app() -> App {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../assets/ysm/default");
        let (pack, _) = Pack::read_dir(&root).expect("shipped pack");
        assets::AvatarRig::test_app(pack)
    }

    impl assets::AvatarRig {
        /// Drives the normal attachment and pose systems with a specified test pack.
        pub(crate) fn test_app(pack: Pack) -> App {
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
                    stores.rig("default".to_owned(), loaded)
                })
                .expect("uploads");
            app.world_mut().insert_resource(AvatarAssets {
                rigs: [("default".to_owned(), rig)].into(),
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
    }

    /// Spawns a player looking `look`, as the game would.
    pub(super) fn spawn_player(app: &mut App, look: Look) -> Entity {
        let player = app
            .world_mut()
            .spawn((
                Player,
                LocalPlayer,
                look,
                Transform::default(),
                Visibility::default(),
            ))
            .id();
        app.world_mut().spawn((
            PlayerCamera,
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
            // Supply the resources the player plugin normally provides.
            .init_resource::<PlayerView>()
            .init_resource::<ViewToRestore>()
            .init_resource::<CameraMode>()
            .init_resource::<InventoryMenu>()
            .init_resource::<GameSettings>()
            .init_resource::<Translations>()
            .init_resource::<ButtonInput<KeyCode>>()
            .insert_resource(HidePlayerAvatar)
            .insert_state(GameState::InGame)
            .add_plugins(AvatarPlugin);
        app.update();
        // Clicks reach the model screen's and the roulette's observers in every app.
        let entity = app.world_mut().spawn_empty().id();
        app.world_mut()
            .trigger(bevy::ui_widgets::Activate { entity });
        app.update();
        let assets = app.world().get_resource::<AvatarAssets>();
        assert!(assets.is_none_or(|assets| assets.rigs.is_empty()));
    }
}
