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
mod menu;
mod physics;
mod save;
mod spawn;

use bevy::input::common_conditions::input_just_pressed;
use bevy::prelude::*;
use voxel_core::GameState;
use voxel_ui::GameSettings;
use voxel_world::{DropStep, DroppedItem, Generator};

pub use components::{
    CameraMode, InWater, LocalIdentity, LocalPlayer, Look, MoveIntent,
    MovementCue, MovementSounds, OnGround, PhysicsPos, Player, PlayerCamera,
    PlayerIdentity, PlayerView, SpectatorCamera, Velocity, ViewToRestore,
    VisualOffset,
};
use debug_hud::DebugHud;
pub use hand::{Gesture, Hand, HandGesture, HandSwing};
use hud::{CarriedPreview, FullNotice, InventoryHud, ItemTooltip};
// Clients may render explored terrain without owning physics or network demand.
pub use hud::{
    ExploredMap, HotbarSelection, InventorySlot, MapPixel, MapProjection,
    MapStats, MapSurface, MinimapHud,
};
use input::CursorCapture;
use interaction::{MinedBlock, Mining};
// Expose confirmed edits separately from requests and the current selection.
pub use interaction::{
    AnimalMotion, AnimalTarget, BlockCommitted, FeedNotice, RemoteBlockAction,
    Target, TargetHit,
};
pub use inventory::{Inventory, Pickup};
use menu::{InventoryInput, InventoryPointer};
pub use menu::{
    InventoryMenu, MenuBlock, MenuControls, RemoteContainerAction,
    RemoteMenuScreen, Screen,
};
pub use voxel_core::PlayerId;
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
        voxel_core::DayTime::configure(app);
        app.add_message::<RemoteContainerAction>()
            .add_message::<RemoteBlockAction>()
            .init_resource::<CameraMode>()
            .init_resource::<PlayerView>()
            .init_resource::<LocalIdentity>()
            .init_resource::<ViewToRestore>()
            .init_resource::<Target>()
            // Only the network mirror can publish explored terrain to this HUD.
            .add_plugins((hud::PerspectiveHud, hud::MinimapHud))
            .add_observer(MinedBlock::commit)
            .add_observer(save::SavedPlayer::save)
            .init_resource::<voxel_render::MiningCracks>()
            .add_message::<inventory::InventoryFull>()
            // Standalone collection and authoritative delivery share one local HUD stream.
            .add_message::<Pickup>()
            .init_resource::<InventoryMenu>()
            .init_resource::<hud::InventoryTint>()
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
                    .in_set(voxel_render::RenderSet::Hands)
                    .before(bevy::transform::TransformSystems::Propagate)
                    .run_if(in_game.clone())
                    .run_if(resource_exists::<voxel_assets::Items>)
                    .run_if(resource_exists::<voxel_assets::Blocks>)
                    .run_if(any_with_component::<LocalPlayer>),
            )
            .add_systems(
                PostUpdate,
                // The chosen font has to be shaped before the available name width is known.
                hud::PickupCaption::fit
                    .after(bevy::ui::UiSystems::PostLayout)
                    .run_if(in_game.clone()),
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
                (
                    InventoryHud::spawn,
                    save::SavedPlayer::restore,
                    (spawn::SpawnSite::prepare, spawn::StarterChest::prepare.run_if(not(resource_exists::<voxel_world::RemoteWorld>)))
                        .chain()
                        .run_if(resource_exists::<Generator>)
                        .run_if(resource_exists::<voxel_assets::Blocks>),
                ),
            )
            .add_systems(
                Update,
                (spawn::SpawnSite::prepare, spawn::StarterChest::prepare.run_if(not(resource_exists::<voxel_world::RemoteWorld>)))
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
                (InventoryMenu::leave, Mining::reset, hud::InventoryTint::clear),
            )
            .add_systems(
                Update,
                Player::spawn
                    .in_set(PlayerSpawnSet)
                    // Flush the player and its saved inventory before local gameplay systems read them.
                    .before(PlayerSet::Input)
                    .before(voxel_world::StreamingSet::Plan)
                    .run_if(in_game.clone())
                    .run_if(resource_exists::<spawn::SpawnSite>)
                    .run_if(not(any_with_component::<LocalPlayer>)),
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
                    // Only the authority may settle the carried stack into storage.
                    InventoryMenu::return_loose.run_if(in_game.clone()).run_if(not(resource_exists::<voxel_world::RemoteWorld>)),
                )
                    .chain()
                    .after(PlayerSet::Camera)
                    .before(PlayerSet::Interact),
            )
            .add_systems(
                Update,
                (
                    // Both slot grids and the pointer must see the same newly sampled column.
                    hud::InventoryTint::track
                        .after(voxel_world::StreamingSet::Apply)
                        .before(InventorySlot::refresh)
                        .before(CarriedPreview::refresh),
                    InventoryHud::focus
                        .run_if(resource_changed::<InventoryMenu>),
                    InventorySlot::refresh,
                    hud::OffhandSlot::follow
                        .run_if(any_match_filter::<(With<LocalPlayer>, Changed<Inventory>)>),
                    hud::FurnaceGauge::refresh,
                    CarriedPreview::refresh,
                    ItemTooltip::refresh.after(InventorySlot::refresh),
                    FullNotice::update,
                    // Use the final held slot and target from this frame.
                    interaction::AnimalHint::update,
                    // Use the same biome sample as the hotbar on this frame.
                    hud::PickupFeed::update.after(hud::InventoryTint::track),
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
                    // A connected client advances its quantized prediction in the network plugin.
                    Player::step_physics.in_set(PlayerSet::Physics).run_if(not(resource_exists::<voxel_world::RemoteWorld>)),
                    Inventory::pick_up
                        .run_if(not(resource_exists::<voxel_world::RemoteWorld>))
                        .after(PlayerSet::Physics)
                        .after(DropStep)
                        .run_if(any_with_component::<DroppedItem>),
                )
                    .run_if(in_game),
            );
    }
}
