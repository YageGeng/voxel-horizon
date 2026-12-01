//! The player: input, fixed-step physics, cameras and interaction.

mod camera;
mod components;
mod debug_hud;
mod hotbar;
mod hud;
mod input;
mod interaction;
mod physics;
mod spawn;

use bevy::input::common_conditions::input_just_pressed;
use bevy::prelude::*;
use voxel_assets::GameState;
use voxel_world::Generator;

pub use components::{
    CameraMode, Look, MoveIntent, OnGround, PhysicsPos, Player, PlayerCamera,
    SpectatorCamera, Velocity,
};
use debug_hud::DebugHud;
pub use hotbar::HotbarSelection;
use hud::HotbarLabel;
pub use interaction::Target;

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
pub struct VoxelPlayerPlugin;

impl Plugin for VoxelPlayerPlugin {
    fn build(&self, app: &mut App) {
        let in_game = in_state(GameState::InGame);
        app.init_resource::<CameraMode>()
            .init_resource::<Target>()
            .init_resource::<HotbarSelection>()
            .add_systems(OnEnter(GameState::InGame), HotbarLabel::spawn)
            .add_systems(
                Update,
                Player::spawn
                    .run_if(in_game.clone())
                    .run_if(resource_exists::<Generator>)
                    .run_if(not(any_with_component::<Player>)),
            )
            .add_systems(
                Update,
                (
                    (
                        MoveIntent::read,
                        CameraMode::toggle,
                        HotbarSelection::select,
                    )
                        .in_set(PlayerSet::Input),
                    PhysicsPos::interpolate.in_set(PlayerSet::Camera),
                    (
                        Target::update,
                        (Target::break_block, Target::place_block).chain(),
                        // After the clicks, so the capturing click does not
                        // also break a block.
                        MoveIntent::capture_cursor,
                        HotbarLabel::refresh,
                        Target::draw
                            .run_if(resource_exists::<GizmoConfigStore>),
                    )
                        .chain()
                        .in_set(PlayerSet::Interact),
                )
                    .run_if(in_game.clone()),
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
            .configure_sets(
                Update,
                (PlayerSet::Input, PlayerSet::Camera, PlayerSet::Interact)
                    .chain(),
            )
            .add_systems(
                FixedUpdate,
                Player::step_physics
                    .in_set(PlayerSet::Physics)
                    .run_if(in_game),
            );
    }
}
