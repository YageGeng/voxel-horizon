//! Fixed-step player movement against a flat test world.

mod common;

use std::sync::Arc;

use bevy::prelude::*;
use voxel_assets::Blocks;
use voxel_block::BlockId;
use voxel_chunk::{Chunk, ChunkPos, LocalPos};
use voxel_player::{InWater, Look, OnGround, Player, Velocity};
use voxel_world::{ChunkData, ChunkMap};

fn on_ground(app: &mut App) -> bool {
    let world = app.world_mut();
    let mut q = world.query_filtered::<&OnGround, With<Player>>();
    q.iter(world).next().expect("player").0
}

#[test]
fn player_falls_and_lands() {
    let mut app = common::player_app(true);
    common::place_player(&mut app, Vec3::new(0.5, common::FEET + 5.0, 0.5));
    for _ in 0..200 {
        app.update();
    }
    assert!(
        (common::feet(&mut app).y - common::FEET).abs() < 0.01,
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
    common::place_player(&mut app, Vec3::new(0.5, common::FEET + 0.5, 0.5));
    for _ in 0..64 {
        app.update();
    }
    app.world_mut()
        .resource_mut::<ButtonInput<KeyCode>>()
        .press(KeyCode::Space);
    // Track the jump height above the floor surface.
    let mut max_y: f32 = 0.0;
    for _ in 0..40 {
        app.update();
        max_y = max_y.max(common::feet(&mut app).y - common::FEET);
    }
    assert!((1.1..1.4).contains(&max_y), "{max_y}");
}

/// Replaces the air chunk above the floor with `cells`, given as water levels or `None`
/// for stone.
fn build(app: &mut App, cells: impl IntoIterator<Item = (IVec3, Option<u8>)>) {
    let registry = Arc::clone(&app.world().resource::<Blocks>().0);
    let block = |name| {
        registry.default_state(registry.block_by_name(name).expect(name))
    };
    let (water, stone) = (block("water"), block("stone"));
    let mut chunk = Chunk::Uniform(BlockId::AIR);
    for (cell, level) in cells {
        let id = level.map_or(stone, |level| {
            registry
                .with_property(water, "level", &level.to_string())
                .expect("water has levels")
        });
        let [x, y, z] = cell.as_uvec3().to_array();
        chunk.set(LocalPos::new(x, y, z).expect("cell in the chunk"), id);
    }
    let entity = *app
        .world()
        .resource::<ChunkMap>()
        .0
        .get(&ChunkPos(IVec3::Y))
        .expect("the air chunk above the floor");
    app.world_mut()
        .entity_mut(entity)
        .insert(ChunkData(Arc::new(chunk)));
}

/// Every cell of the box from `min` to `max`, inclusive.
fn cells(min: IVec3, max: IVec3) -> impl Iterator<Item = IVec3> {
    (min.x..=max.x).flat_map(move |x| {
        (min.y..=max.y).flat_map(move |y| {
            (min.z..=max.z).map(move |z| IVec3::new(x, y, z))
        })
    })
}

/// The player's velocity.
fn velocity(app: &mut App) -> Vec3 {
    let world = app.world_mut();
    let mut q = world.query_filtered::<&Velocity, With<Player>>();
    q.iter(world).next().expect("player").0
}

/// Runs `steps` fixed steps, returning the highest feet height above the floor on the way.
fn run(app: &mut App, steps: usize) -> f32 {
    (0..steps).fold(f32::MIN, |high, _| {
        app.update();
        high.max(common::feet(app).y - common::FEET)
    })
}

/// In deep water the player sinks at the vanilla slow pace, swims up while jumping and
/// then bobs at the surface instead of flying out.
#[test]
fn water_slows_sinking_and_jumping_swims_up() {
    let mut app = common::player_app(true);
    build(
        &mut app,
        cells(IVec3::ZERO, IVec3::new(15, 3, 15)).map(|c| (c, Some(0))),
    );
    common::place_player(&mut app, Vec3::new(8.5, common::FEET + 1.5, 8.5));
    run(&mut app, 64);
    let sinking = velocity(&mut app).y;
    assert!((-0.55..-0.45).contains(&sinking), "{sinking}");
    assert!(common::feet(&mut app).y > common::FEET + 1.0);
    let world = app.world_mut();
    let wet = world
        .query::<&InWater>()
        .single(world)
        .expect("one player")
        .0;
    assert!(wet, "the swimmer is in water");
    app.world_mut()
        .resource_mut::<ButtonInput<KeyCode>>()
        .press(KeyCode::Space);
    run(&mut app, 64);
    let rising = velocity(&mut app).y;
    assert!((3.3..3.55).contains(&rising), "{rising}");
    // The surface is 8/9 above the top water cell at y = 3.
    let high = run(&mut app, 320);
    assert!((3.5..4.5).contains(&high), "{high}");
}

/// A current carries a standing player downstream at the vanilla drift speed.
#[test]
fn current_pushes_swimmers_downstream() {
    let mut app = common::player_app(true);
    // Levels rise toward +x, so the water flows that way.
    build(
        &mut app,
        cells(IVec3::ZERO, IVec3::new(7, 0, 15))
            .map(|c| (c, Some(c.x.unsigned_abs() as u8))),
    );
    common::place_player(&mut app, Vec3::new(3.5, common::FEET, 8.5));
    run(&mut app, 64);
    let drift = velocity(&mut app);
    assert!((1.25..1.45).contains(&drift.x), "{drift}");
    assert!(drift.z.abs() < 1e-3);
    assert!(common::feet(&mut app).x > 4.0);
}

/// Compare a wall-bound fall with ordinary sinking in the same column and time interval.
#[test]
fn waterfall_push_accelerates_a_swimmer_down_the_wall() {
    let measure = |level| {
        let mut app = common::player_app(true);
        build(
            &mut app,
            (0..=12).flat_map(|y| {
                [
                    (IVec3::new(7, y, 8), None),
                    (IVec3::new(8, y, 8), Some(level)),
                ]
            }),
        );
        common::place_player(&mut app, Vec3::new(8.5, common::FEET + 8., 8.5));
        run(&mut app, 48);
        velocity(&mut app)
    };
    // Only the water state changes. A stronger downward push gives a more negative velocity.
    let sinking = measure(0);
    let drift = measure(8);
    assert!(
        drift.y < sinking.y && sinking.y < 0.,
        "fall {drift}, still {sinking}"
    );
    assert!(drift.xz().length() < 1e-4);
}

/// Swimming into a one-block shore hops the player out onto it.
#[test]
fn swimmers_hop_onto_a_one_block_shore() {
    let mut app = common::player_app(true);
    build(
        &mut app,
        cells(IVec3::ZERO, IVec3::new(15, 0, 15))
            .map(|c| (c, (c.x < 8).then_some(0))),
    );
    common::place_player(&mut app, Vec3::new(6.5, common::FEET, 8.5));
    {
        let world = app.world_mut();
        let mut q = world.query_filtered::<&mut Look, With<Player>>();
        // Facing +x.
        q.single_mut(world).unwrap().yaw = -std::f32::consts::FRAC_PI_2;
    }
    let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
    keys.press(KeyCode::KeyW);
    keys.press(KeyCode::Space);
    // The shore fills y 0..1 east of x = 8, so getting past its edge means climbing it.
    let ashore = (0..256).find_map(|_| {
        app.update();
        Some(common::feet(&mut app)).filter(|feet| feet.x > 8.5)
    });
    let feet = ashore.expect("the swimmer leaves the water");
    assert!(feet.y >= common::FEET + 0.99, "{feet}");
}

/// Water up to 0.4 deep still lets a grounded player jump out normally.
#[test]
fn shallow_water_still_allows_a_normal_jump() {
    let mut app = common::player_app(true);
    // Level 6 holds two eighths: 2/9 of a block deep.
    build(
        &mut app,
        cells(IVec3::ZERO, IVec3::new(15, 0, 15)).map(|c| (c, Some(6))),
    );
    common::place_player(&mut app, Vec3::new(8.5, common::FEET, 8.5));
    run(&mut app, 64);
    app.world_mut()
        .resource_mut::<ButtonInput<KeyCode>>()
        .press(KeyCode::Space);
    let high = run(&mut app, 40);
    assert!((1.0..1.5).contains(&high), "{high}");
}

/// Render corrections decay over wall-clock frames without shifting the collision body.
#[test]
fn camera_smooths_only_the_rendered_feet() {
    use bevy::time::TimeUpdateStrategy;
    use std::time::Duration;
    use voxel_player::{PhysicsPos, VisualOffset};

    let mut app = common::player_app(false);
    let feet = Vec3::splat(8.0);
    common::place_player(&mut app, feet);
    common::local_component_mut::<VisualOffset>(&mut app).0 = Vec3::X;
    app.insert_resource(TimeUpdateStrategy::ManualDuration(
        Duration::from_millis(50),
    ));
    for frame in [1.0_f32, 2.0] {
        app.update();
        let rendered = common::local_component::<Transform>(&app).translation;
        let physics = common::local_component::<PhysicsPos>(&app);
        assert_eq!(physics.curr, feet);
        assert!(
            rendered.distance(feet + Vec3::X * (-frame * 0.5).exp()) < 1e-5
        );
    }
}
