//! The player: input, fixed-step physics, cameras and interaction.

mod camera;
mod components;
mod debug_hud;
mod hand;
mod held_light;
mod hud;
mod input;
mod interaction;
mod inventory;
mod knapping;
mod menu;
mod physics;
mod save;
mod spawn;

use bevy::input::common_conditions::input_just_pressed;
use bevy::prelude::*;
use voxel_state::GameState;
use voxel_ui::GameSettings;
use voxel_world::{DropStep, DroppedItem, Generator};

pub use components::{
    CameraMode, InWater, Look, MoveIntent, OnGround, PhysicsPos, Player,
    PlayerCamera, PlayerView, SpectatorCamera, Velocity, ViewToRestore,
};
use debug_hud::DebugHud;
pub use hand::{
    ArmsOverride, Gesture, Hand, HandGesture, HandSwing, KnapArms, OffHandTaken,
};
use hud::{CarriedPreview, FullNotice, InventoryHud, ItemTooltip};
pub use hud::{HotbarSelection, InventorySlot};
use input::CursorCapture;
pub use interaction::Target;
use interaction::{MinedBlock, Mining};
pub use inventory::Inventory;
pub use knapping::{
    Blow, KnapCell, KnapCore, KnapHover, Knapping, Session, Work,
};
use menu::{InventoryInput, InventoryPointer};
pub use menu::{InventoryMenu, MenuControls, Screen};
pub use voxel_inventory::{Item, ItemStack, TransferAmount};

/// The system that spawns the player and its cameras at world entry.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, SystemSet)]
pub struct PlayerSpawnSet;

/// Ordered player phases.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, SystemSet)]
pub enum PlayerSet {
    /// Read keyboard and mouse.
    Input,
    /// Fixed-step movement (in `FixedUpdate`).
    Physics,
    /// Interpolate transforms and orient cameras.
    Camera,
    /// Target, break and place blocks.
    Interact,
}

/// Player movement, cameras and block interaction.
/// Install [`voxel_ui::SettingsUi`] or [`voxel_ui::VoxelUiPlugin`] alongside it
/// to provide settings and localized text.
pub struct VoxelPlayerPlugin;

impl Plugin for VoxelPlayerPlugin {
    /// Registers the player systems and observes shared modal requests.
    fn build(&self, app: &mut App) {
        let in_game = in_state(GameState::InGame);
        app.init_resource::<CameraMode>()
            .init_resource::<PlayerView>()
            .init_resource::<ViewToRestore>()
            .init_resource::<Target>()
            .init_resource::<Mining>()
            .init_resource::<HandSwing>()
            .init_resource::<ArmsOverride>()
            .init_resource::<OffHandTaken>()
            .init_resource::<HandGesture>()
            .add_plugins((knapping::KnappingPlugin, hud::PerspectiveHud))
            .add_observer(MinedBlock::commit)
            .add_observer(save::SavedPlayer::save)
            .init_resource::<voxel_render::MiningCracks>()
            .init_resource::<Inventory>()
            .add_message::<inventory::InventoryFull>()
            .init_resource::<HotbarSelection>()
            .init_resource::<InventoryMenu>()
            // Initialize storage idempotently for headless tests without VoxelWorldPlugin.
            .init_resource::<voxel_world::Chests>()
            .init_resource::<voxel_world::Furnaces>()
            .add_observer(InventoryMenu::open_block)
            .add_observer(InventoryMenu::close_screen)
            .add_observer(InventoryMenu::turn_page)
            .init_resource::<InventoryPointer>()
            .add_message::<CursorCapture>()
            .add_observer(InventorySlot::enter)
            .add_observer(InventorySlot::leave)
            .init_resource::<voxel_render::HeldLight>()
            .add_systems(
                PostUpdate,
                Inventory::publish_held_light
                    .after(bevy::transform::TransformSystems::Propagate)
                    .run_if(in_game.clone())
                    .run_if(resource_exists::<voxel_assets::Items>)
                    .run_if(resource_exists::<voxel_assets::Blocks>)
                    .run_if(any_with_component::<Player>),
            )
            .add_systems(
                PostUpdate,
                InventoryPointer::record_layout_scale
                    .after(bevy::ui::UiSystems::Layout)
                    .run_if(in_game.clone()),
            )
            .add_message::<bevy::window::WindowEvent>()
            .add_systems(
                OnEnter(GameState::InGame),
                (InventoryHud::spawn, save::SavedPlayer::restore),
            )
            .add_systems(
                Update,
                (spawn::SpawnSite::prepare, spawn::StarterChest::prepare)
                    .chain()
                    .before(Player::spawn)
                    .run_if(in_game.clone())
                    .run_if(not(resource_exists::<spawn::SpawnSite>))
                    .run_if(resource_exists::<Generator>)
                    .run_if(resource_exists::<voxel_assets::Blocks>),
            )
            .add_systems(OnExit(GameState::InGame), spawn::StarterChest::clear)
            .add_systems(
                Update,
                // Like a player placement, edit previously loaded terrain before planning the next stream.
                spawn::StarterChest::place
                    .after(Player::spawn)
                    .before(PlayerSet::Interact)
                    .run_if(in_game.clone())
                    .run_if(resource_exists::<spawn::StarterChest>),
            )
            .add_systems(
                PreUpdate,
                InventoryMenu::toggle
                    .after(bevy::input::InputSystems)
                    .run_if(in_game.clone()),
            )
            .add_systems(
                OnExit(GameState::InGame),
                (InventoryMenu::leave, Mining::reset),
            )
            .add_systems(
                Update,
                Player::spawn
                    .in_set(PlayerSpawnSet)
                    .before(voxel_world::StreamingSet::Plan)
                    .run_if(in_game.clone())
                    .run_if(resource_exists::<spawn::SpawnSite>)
                    .run_if(not(any_with_component::<Player>)),
            )
            .add_systems(
                Update,
                (
                    (
                        MoveIntent::read.run_if(InventoryMenu::gameplay),
                        // A simultaneous F4 owns the mode transition and preserves the chosen lens.
                        PlayerView::toggle
                            .run_if(input_just_pressed(KeyCode::F5))
                            .run_if(not(input_just_pressed(KeyCode::F4)))
                            .run_if(InventoryMenu::gameplay),
                        CameraMode::toggle
                            .run_if(InventoryMenu::allows_camera_switch),
                    )
                        .in_set(PlayerSet::Input),
                    (PhysicsPos::interpolate, camera::FollowCamera::position)
                        .chain()
                        .in_set(PlayerSet::Camera),
                    (
                        // Resolve gameplay targeting after a right click has changed the sightline.
                        Target::place_block
                            .run_if(InventoryMenu::gameplay)
                            .run_if(input_just_pressed(MouseButton::Right)),
                        Target::update.run_if(InventoryMenu::gameplay),
                        Mining::update,
                        // After the clicks, so the capturing click does not
                        // also break a block.
                        CursorCapture::apply.run_if(InventoryMenu::gameplay),
                        Target::draw
                            .run_if(InventoryMenu::gameplay)
                            .run_if(resource_exists::<GizmoConfigStore>),
                    )
                        .chain()
                        .in_set(PlayerSet::Interact),
                )
                    .run_if(in_game.clone()),
            )
            .add_systems(
                Update,
                PlayerCamera::apply_fov.run_if(
                    resource_changed::<GameSettings>
                        .or_eager(any_match_filter::<Added<PlayerCamera>>)
                        .or_eager(any_match_filter::<Added<SpectatorCamera>>),
                ),
            )
            .add_systems(
                Update,
                (
                    DebugHud::toggle
                        .in_set(PlayerSet::Input)
                        .run_if(input_just_pressed(KeyCode::F3)),
                    DebugHud::refresh
                        .after(voxel_world::StreamingSet::Apply)
                        .run_if(any_with_component::<DebugHud>),
                )
                    .chain()
                    .run_if(in_game.clone()),
            )
            .add_systems(
                Update,
                (
                    InventoryInput::organize,
                    InventoryMenu::return_loose.run_if(in_game.clone()),
                )
                    .chain()
                    .after(PlayerSet::Camera)
                    .before(PlayerSet::Interact),
            )
            .add_systems(
                Update,
                (
                    InventoryHud::focus
                        .run_if(resource_changed::<InventoryMenu>),
                    InventorySlot::refresh,
                    hud::OffhandSlot::follow
                        .run_if(resource_changed::<Inventory>),
                    hud::FurnaceGauge::refresh,
                    CarriedPreview::refresh,
                    ItemTooltip::refresh.after(InventorySlot::refresh),
                    FullNotice::update,
                )
                    .after(PlayerSet::Interact)
                    .run_if(in_game.clone()),
            )
            .configure_sets(
                Update,
                (PlayerSet::Input, PlayerSet::Camera, PlayerSet::Interact)
                    .chain(),
            )
            .add_systems(
                FixedUpdate,
                (
                    Player::step_physics.in_set(PlayerSet::Physics),
                    Inventory::pick_up
                        .after(PlayerSet::Physics)
                        .after(DropStep)
                        .run_if(any_with_component::<DroppedItem>),
                )
                    .run_if(in_game),
            );
    }
}
