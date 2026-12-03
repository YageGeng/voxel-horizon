//! End-to-end timing, target identity, and continuous bare-hand mining.

mod common;

use bevy::ecs::system::RunSystemOnce;
use bevy::input::{ButtonState, mouse::MouseButtonInput};
use bevy::prelude::*;
use bevy::time::TimeUpdateStrategy;
use std::time::Duration;
use voxel_block::BlockId;
use voxel_player::Target;
use voxel_render::MiningCracks;
use voxel_world::{ReadVoxels, VoxelReader, VoxelWorld};

const FRONT: IVec3 = IVec3::new(2, 1, 2);

struct Scene(App);

impl Scene {
    /// Faces a stable horizontal row of loaded cells, with a configurable render frame duration.
    fn new(hz: u32) -> Self {
        let mut app = common::player_app(true);
        app.insert_resource(TimeUpdateStrategy::ManualDuration(
            Duration::from_secs_f64(1. / f64::from(hz)),
        ));
        common::place_player(&mut app, Vec3::new(2.5, 0., 4.5));
        app.update();
        app.update();
        Self(app)
    }

    /// Replaces the target synchronously so an in-flight attempt can observe a changed state.
    fn place(&mut self, cell: IVec3, name: &str) -> BlockId {
        let id = common::id(&self.0, name);
        self.0
            .world_mut()
            .run_system_once(move |mut world: VoxelWorld<'_, '_>| {
                world.set_block(cell, id)
            })
            .expect("edit system runs")
            .expect("target is editable");
        id
    }

    /// Starts a physical press and advances through its first frame.
    fn press(&mut self) {
        self.0.world_mut().write_message(MouseButtonInput {
            button: MouseButton::Left,
            state: ButtonState::Pressed,
            window: Entity::PLACEHOLDER,
        });
        self.0.update();
    }

    /// Reads the state committed by the production editing system.
    fn block(&mut self, cell: IVec3) -> BlockId {
        self.0
            .world_mut()
            .run_system_once(move |world: VoxelReader<'_, '_>| {
                world.block(cell)
            })
            .expect("reader system runs")
            .expect("cell remains loaded")
    }

    /// Advances an exact number of display frames.
    fn frames(&mut self, n: u32) {
        for _ in 0..n {
            self.0.update();
        }
    }
}

/// A continuous press removes zero-hardness grass immediately and gives each subsequent block its own duration.
#[test]
fn held_mining_uses_game_time_and_each_new_targets_hardness() {
    for hz in [16, 64] {
        let mut scene = Scene::new(hz);
        scene.place(FRONT, "tall_grass");
        let dirt = scene.place(FRONT - IVec3::Z, "dirt");
        let stone = scene.place(FRONT - 2 * IVec3::Z, "stone");
        scene.press();
        assert_eq!(scene.block(FRONT), BlockId::AIR);
        scene.frames(hz * 3 / 4);
        assert_eq!(scene.block(FRONT - IVec3::Z), dirt);
        scene.frames(1);
        assert_eq!(scene.block(FRONT - IVec3::Z), BlockId::AIR);
        scene.frames(hz * 3 / 2);
        assert_eq!(scene.block(FRONT - 2 * IVec3::Z), stone);
        scene.frames(1);
        assert_eq!(scene.block(FRONT - 2 * IVec3::Z), BlockId::AIR);
    }
}

/// Retargeting, even to an identical block, and editing the held cell both restart damage.
#[test]
fn a_different_cell_or_state_never_inherits_elapsed_time() {
    let mut scene = Scene::new(64);
    let stone = scene.place(FRONT, "stone");
    scene.place(FRONT + IVec3::X, "stone");
    scene.press();
    scene.frames(80);
    common::place_player(&mut scene.0, Vec3::new(3.5, 0., 4.5));
    scene.frames(30);
    assert_eq!(
        scene.0.world().resource::<Target>().0.unwrap().cell,
        FRONT + IVec3::X
    );
    assert_eq!(scene.block(FRONT), stone);
    assert_eq!(scene.block(FRONT + IVec3::X), stone);
    let dirt = scene.place(FRONT + IVec3::X, "dirt");
    scene.frames(48);
    assert_eq!(scene.block(FRONT + IVec3::X), dirt);
    assert!(scene.0.world().resource::<MiningCracks>().0.is_some());
    scene.frames(1);
    assert_eq!(scene.block(FRONT + IVec3::X), BlockId::AIR);
    assert!(scene.0.world().resource::<MiningCracks>().0.is_none());
}

/// A complete click between frames can harvest grass but must not leave visible damage on stone.
#[test]
fn subframe_taps_only_break_zero_hardness_blocks() {
    let mut scene = Scene::new(16);
    for (kind, instant) in [("stone", false), ("tall_grass", true)] {
        let original = scene.place(FRONT, kind);
        for state in [ButtonState::Pressed, ButtonState::Released] {
            scene.0.world_mut().write_message(MouseButtonInput {
                button: MouseButton::Left,
                state,
                window: Entity::PLACEHOLDER,
            });
        }
        scene.frames(1);
        assert_eq!(
            scene.block(FRONT),
            if instant { BlockId::AIR } else { original }
        );
        assert!(scene.0.world().resource::<MiningCracks>().0.is_none());
    }
}

/// Turning away on the exact completion frame must protect the previous target.
#[test]
fn turning_away_on_the_deadline_cancels_mining() {
    let mut scene = Scene::new(64);
    let stone = scene.place(FRONT, "stone");
    scene.press();
    scene.frames(95);
    let world = scene.0.world_mut();
    world
        .query::<&mut voxel_player::Look>()
        .single_mut(world)
        .unwrap()
        .yaw = std::f32::consts::PI;
    scene.frames(1);
    assert_eq!(scene.block(FRONT), stone);
}

/// A successful placement changes the sightline before a held mining press may finish.
#[test]
fn a_new_occluder_on_the_deadline_protects_the_old_target() {
    let mut scene = Scene::new(64);
    let stone = scene.place(FRONT, "stone");
    let log = scene
        .0
        .world()
        .resource::<voxel_assets::Blocks>()
        .0
        .block_by_name("log")
        .unwrap();
    assert!(
        scene
            .0
            .world_mut()
            .resource_mut::<voxel_player::Inventory>()
            .collect_one(log)
    );
    scene.press();
    scene.frames(95);
    scene.0.world_mut().write_message(MouseButtonInput {
        button: MouseButton::Right,
        state: ButtonState::Pressed,
        window: Entity::PLACEHOLDER,
    });
    scene.frames(1);
    assert_ne!(scene.block(FRONT + IVec3::Z), BlockId::AIR);
    assert_eq!(scene.block(FRONT), stone);
}

/// Decimal pack values expire on the expected game-clock tick, including exact frame boundaries.
#[test]
fn decimal_hardness_finishes_on_its_deadline() {
    for (kind, frames) in [("leaves", 6), ("glass", 9), ("gravel", 18)] {
        let mut scene = Scene::new(20);
        let original = scene.place(FRONT, kind);
        scene.press();
        scene.frames(frames - 1);
        assert_eq!(scene.block(FRONT), original, "{kind}");
        scene.frames(1);
        assert_eq!(scene.block(FRONT), BlockId::AIR, "{kind}");
    }
}

/// The rear lens can sit beyond reach while the same held swing finishes at the original deadline.
#[test]
fn third_person_keeps_the_eye_ray_and_mining_deadline() {
    use voxel_player::{PlayerCamera, PlayerView};
    let mut scene = Scene::new(64);
    scene.place(FRONT, "dirt");
    scene.press();
    scene.frames(24);
    let phase = |app: &App| {
        app.world()
            .resource::<voxel_player::HandSwing>()
            .phase(app.world().resource::<Time<Virtual>>().elapsed())
            .unwrap()
    };
    let before = phase(&scene.0);
    scene
        .0
        .world_mut()
        .write_message(bevy::input::keyboard::KeyboardInput {
            key_code: KeyCode::F5,
            logical_key: bevy::input::keyboard::Key::F5,
            state: ButtonState::Pressed,
            text: None,
            repeat: false,
            window: Entity::PLACEHOLDER,
        });
    scene.frames(1);
    assert_eq!(*scene.0.world().resource::<PlayerView>(), PlayerView::Rear);
    assert!((phase(&scene.0) - before - 1. / (64. * 0.30)).abs() < 1e-5);
    let world = scene.0.world_mut();
    let mut camera = world.query_filtered::<&Transform, With<PlayerCamera>>();
    assert!(camera.single(world).unwrap().translation.z > 3.);
    assert_eq!(world.resource::<Target>().0.unwrap().cell, FRONT);
    scene.frames(23);
    assert_eq!(scene.block(FRONT), BlockId::AIR);
}

/// Even an empty-air tap wholly between frames starts one full visual swing.
#[test]
fn tap_swings_without_a_target_and_settles() {
    let mut scene = Scene::new(64);
    for state in [ButtonState::Pressed, ButtonState::Released] {
        scene.0.world_mut().write_message(MouseButtonInput {
            button: MouseButton::Left,
            state,
            window: Entity::PLACEHOLDER,
        });
    }
    scene.frames(1);
    let swinging = |app: &App| {
        app.world()
            .resource::<voxel_player::HandSwing>()
            .phase(app.world().resource::<Time<Virtual>>().elapsed())
            .is_some()
    };
    assert!(swinging(&scene.0));
    scene.frames(8);
    assert!(swinging(&scene.0));
    scene.frames(30);
    assert!(!swinging(&scene.0));
}

/// Input regained with a still-held button cannot resume mining or a canceled swing.
#[test]
fn focus_loss_cancels_the_hand_until_a_new_press() {
    use bevy::window::{CursorGrabMode, CursorOptions, PrimaryWindow};
    use voxel_player::HandSwing;
    let mut scene = Scene::new(64);
    let window = scene
        .0
        .world_mut()
        .spawn((
            Window::default(),
            PrimaryWindow,
            CursorOptions {
                grab_mode: CursorGrabMode::Locked,
                ..default()
            },
        ))
        .id();
    scene.place(FRONT, "stone");
    scene.press();
    let swinging = |app: &App| {
        app.world()
            .resource::<HandSwing>()
            .phase(app.world().resource::<Time<Virtual>>().elapsed())
            .is_some()
    };
    assert!(swinging(&scene.0));
    scene
        .0
        .world_mut()
        .get_mut::<Window>(window)
        .unwrap()
        .focused = false;
    scene.frames(1);
    assert!(!swinging(&scene.0));
    scene
        .0
        .world_mut()
        .get_mut::<Window>(window)
        .unwrap()
        .focused = true;
    scene.frames(16);
    assert!(!swinging(&scene.0));
    assert!(scene.0.world().resource::<MiningCracks>().0.is_none());
}

/// A block only reachable by starting the ray between the back camera and the player's head is ignored.
#[test]
fn a_block_behind_the_player_cannot_be_mined_in_rear_view() {
    use voxel_player::PlayerView;
    let mut scene = Scene::new(32);
    let behind = IVec3::new(2, 1, 6);
    let original = scene.place(behind, "tall_grass");
    scene.0.insert_resource(PlayerView::Rear);
    scene.press();
    assert!(scene.0.world().resource::<Target>().0.is_none());
    assert_eq!(scene.block(behind), original);
}

/// Two distinct taps inside the first stroke preserve the follow-up even after both releases.
#[test]
fn rapid_double_tap_finishes_two_strokes() {
    let mut scene = Scene::new(60);
    for _ in 0..2 {
        for state in [ButtonState::Pressed, ButtonState::Released] {
            scene.0.world_mut().write_message(MouseButtonInput {
                button: MouseButton::Left,
                state,
                window: Entity::PLACEHOLDER,
            });
        }
        scene.frames(9);
    }
    scene.frames(6);
    let phase = |app: &App| {
        app.world()
            .resource::<voxel_player::HandSwing>()
            .phase(app.world().resource::<Time<Virtual>>().elapsed())
    };
    assert!(phase(&scene.0).is_some());
    scene.frames(20);
    assert!(phase(&scene.0).is_none());
}

/// The camera can see a neighboring block from either shoulder, but eye reach governs the whole swing.
#[test]
fn swapping_shoulders_while_mining_keeps_the_hit_and_deadline() {
    use voxel_player::{PlayerView, ShoulderSide};
    let mut scene = Scene::new(64);
    scene.place(FRONT, "dirt");
    let stone = scene.place(FRONT + IVec3::X, "stone");
    scene.place(FRONT - IVec3::X, "stone");
    scene.0.insert_resource(PlayerView::Shoulder);
    scene.press();
    let first = scene.0.world().resource::<Target>().0.unwrap();
    assert_eq!(first.cell, FRONT);
    scene.frames(24);
    scene
        .0
        .world_mut()
        .write_message(bevy::input::keyboard::KeyboardInput {
            key_code: KeyCode::KeyU,
            logical_key: bevy::input::keyboard::Key::Character("u".into()),
            state: ButtonState::Pressed,
            text: None,
            repeat: false,
            window: Entity::PLACEHOLDER,
        });
    scene.frames(24 - 1);
    assert_eq!(
        *scene.0.world().resource::<ShoulderSide>(),
        ShoulderSide::Left
    );
    assert_eq!(scene.0.world().resource::<Target>().0, Some(first));
    assert_ne!(scene.block(FRONT), BlockId::AIR);
    scene.frames(1);
    assert_eq!(scene.block(FRONT), BlockId::AIR);
    for side in [IVec3::X, IVec3::NEG_X] {
        assert_eq!(scene.block(FRONT + side), stone);
    }
}
