//! Targeting, breaking and placing blocks.

mod common;

use bevy::ecs::system::RunSystemOnce;
use bevy::input::ButtonState;
use bevy::input::mouse::MouseButtonInput;
use bevy::prelude::*;
use voxel_block::BlockId;
use voxel_player::{Look, Player};
use voxel_world::{ReadVoxels, VoxelReader, VoxelWorld};

fn look(app: &mut App, yaw: f32, pitch: f32) {
    let world = app.world_mut();
    let mut q = world.query_filtered::<&mut Look, With<Player>>();
    for mut l in q.iter_mut(world) {
        *l = Look { yaw, pitch };
    }
}

fn click(app: &mut App, button: MouseButton) {
    app.world_mut().write_message(MouseButtonInput {
        button,
        state: ButtonState::Pressed,
        window: Entity::PLACEHOLDER,
    });
    app.update();
    app.world_mut().write_message(MouseButtonInput {
        button,
        state: ButtonState::Released,
        window: Entity::PLACEHOLDER,
    });
    app.update();
}

fn block(app: &mut App, cell: IVec3) -> Option<BlockId> {
    app.world_mut()
        .run_system_once(move |r: VoxelReader<'_, '_>| r.block(cell))
        .expect("system runs")
}

fn standing(app: &mut App, feet: Vec3) {
    common::place_player(app, feet);
    for _ in 0..4 {
        app.update();
    }
}

#[test]
fn breaking_sets_air() {
    let mut app = common::player_app(true);
    standing(&mut app, Vec3::new(0.5, 0.0, 0.5));
    look(&mut app, 0.0, -1.5);
    app.update();
    click(&mut app, MouseButton::Left);
    assert_eq!(block(&mut app, IVec3::new(0, -1, 0)), Some(BlockId::AIR));
}

#[test]
fn placing_inside_player_is_rejected() {
    let mut app = common::player_app(true);
    standing(&mut app, Vec3::new(0.5, 0.0, 0.5));
    look(&mut app, 0.0, -1.5);
    app.update();
    click(&mut app, MouseButton::Right);
    assert_eq!(block(&mut app, IVec3::ZERO), Some(BlockId::AIR));
}

#[test]
fn placing_log_on_east_face_sets_axis_x() {
    let mut app = common::player_app(true);
    let stone = common::id(&app, "stone");
    app.world_mut()
        .run_system_once(move |mut w: VoxelWorld<'_, '_>| {
            w.set_block(IVec3::new(2, 1, 0), stone)
        })
        .expect("system runs")
        .expect("edit applies");
    standing(&mut app, Vec3::new(4.5, 0.0, 0.5));
    // Yaw +90 degrees looks along -X, at the stone's east face.
    look(&mut app, std::f32::consts::FRAC_PI_2, 0.0);
    app.update();
    click(&mut app, MouseButton::Right);
    let placed = block(&mut app, IVec3::new(3, 1, 0)).expect("loaded");
    let registry = &app.world().resource::<voxel_assets::Blocks>().0;
    assert_eq!(registry.block_of(placed).name.to_string(), "horizon:log");
    assert_eq!(registry.property(placed, "axis"), Some("x"));
}

/// Places a log against the east face of stone at (2,1,0) while the cell
/// in front, (3,1,0), holds `occupant`; returns that cell afterwards.
fn place_into(occupant: &str) -> (App, BlockId) {
    let mut app = common::player_app(true);
    let stone = common::id(&app, "stone");
    let occupant = common::id(&app, occupant);
    app.world_mut()
        .run_system_once(move |mut w: VoxelWorld<'_, '_>| {
            w.set_block(IVec3::new(2, 1, 0), stone)?;
            w.set_block(IVec3::new(3, 1, 0), occupant)
        })
        .expect("system runs")
        .expect("edits apply");
    standing(&mut app, Vec3::new(4.5, 0.0, 0.5));
    // Yaw +90 degrees looks along -X, through (3,1,0) at the stone.
    look(&mut app, std::f32::consts::FRAC_PI_2, 0.0);
    app.update();
    click(&mut app, MouseButton::Right);
    let cell = block(&mut app, IVec3::new(3, 1, 0)).expect("loaded");
    (app, cell)
}

/// Blocks replace members of `horizon:replaceable`, such as water.
#[test]
fn placement_replaces_only_tagged_blocks() {
    let (app, cell) = place_into("water");
    let registry = &app.world().resource::<voxel_assets::Blocks>().0;
    assert_eq!(registry.block_of(cell).name.to_string(), "horizon:log");
}

/// A non-solid block outside the tag is not replaced.
#[test]
fn untagged_non_solid_block_is_kept() {
    let (app, cell) = place_into("rail");
    assert_eq!(cell, common::id(&app, "rail"));
}
