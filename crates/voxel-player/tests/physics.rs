//! Fixed-step player movement against a flat test world.

mod common;

use bevy::prelude::*;
use voxel_player::{OnGround, Player};

fn on_ground(app: &mut App) -> bool {
    let world = app.world_mut();
    let mut q = world.query_filtered::<&OnGround, With<Player>>();
    q.iter(world).next().expect("player").0
}

#[test]
fn player_falls_and_lands() {
    let mut app = common::player_app(true);
    common::place_player(&mut app, Vec3::new(0.5, 5.0, 0.5));
    for _ in 0..200 {
        app.update();
    }
    assert!(
        common::feet(&mut app).y.abs() < 0.01,
        "{}",
        common::feet(&mut app)
    );
    assert!(on_ground(&mut app));
}

#[test]
fn physics_frozen_without_chunk_data() {
    let mut app = common::player_app(false);
    common::place_player(&mut app, Vec3::new(0.5, 5.0, 0.5));
    for _ in 0..100 {
        app.update();
    }
    assert!(
        (common::feet(&mut app) - Vec3::new(0.5, 5.0, 0.5)).length() < 1e-6
    );
}

#[test]
fn jump_reaches_about_one_and_a_quarter_blocks() {
    let mut app = common::player_app(true);
    common::place_player(&mut app, Vec3::new(0.5, 0.5, 0.5));
    for _ in 0..64 {
        app.update();
    }
    app.world_mut()
        .resource_mut::<ButtonInput<KeyCode>>()
        .press(KeyCode::Space);
    let mut max_y: f32 = 0.0;
    for _ in 0..40 {
        app.update();
        max_y = max_y.max(common::feet(&mut app).y);
    }
    assert!((1.1..1.4).contains(&max_y), "{max_y}");
}
