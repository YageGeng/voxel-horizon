//! End-to-end timing, target identity, tools, and continuous mining.

mod common;

use bevy::ecs::system::RunSystemOnce;
use bevy::input::{ButtonState, mouse::MouseButtonInput};
use bevy::prelude::*;
use bevy::time::TimeUpdateStrategy;
use std::time::Duration;
use voxel_block::BlockId;
use voxel_player::{HotbarSelection, Inventory, Item, Target};
use voxel_render::MiningCracks;
use voxel_world::{
    Debris, DroppedItem, MiningDebris, ReadVoxels, VoxelReader, VoxelWorld,
};

const FRONT: IVec3 = IVec3::new(2, 1, 2);

struct Scene(App);

/// Debris requests triggered by the production mining systems, by kind.
#[derive(Default, Resource)]
struct Thrown {
    hits: u32,
    breaks: u32,
}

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

    /// Puts the pickaxe in the first hotbar slot and holds hotbar slot `slot`.
    fn hold(&mut self, slot: usize) {
        let pickaxe = common::item(&self.0, "stone_pickaxe");
        let mut inventory = self.0.world_mut().resource_mut::<Inventory>();
        if inventory.stack(0).is_none() {
            assert!(inventory.collect_one(pickaxe));
        }
        self.0
            .insert_resource(HotbarSelection::new(slot).expect("hotbar slot"));
    }

    /// Items of the dropped stacks in the world.
    fn drops(&mut self) -> Vec<Item> {
        let world = self.0.world_mut();
        world
            .query::<&DroppedItem>()
            .iter(world)
            .map(|drop| drop.stack().item)
            .collect()
    }

    /// Advances an exact number of display frames.
    fn frames(&mut self, n: u32) {
        for _ in 0..n {
            self.0.update();
        }
    }

    /// Ends the physical press and advances through its frame.
    fn release(&mut self) {
        self.0.world_mut().write_message(MouseButtonInput {
            button: MouseButton::Left,
            state: ButtonState::Released,
            window: Entity::PLACEHOLDER,
        });
        self.0.update();
    }

    /// Starts counting debris requests alongside the production observer.
    fn count_debris(&mut self) {
        self.0.init_resource::<Thrown>().add_observer(
            |event: On<'_, '_, MiningDebris>,
             mut thrown: ResMut<'_, Thrown>| {
                match *event {
                    MiningDebris::Hit { .. } => thrown.hits += 1,
                    MiningDebris::Break { .. } => thrown.breaks += 1,
                    MiningDebris::Chips { .. } => {}
                }
            },
        );
    }

    /// Requests counted so far as `(hits, breaks)`.
    fn thrown(&self) -> (u32, u32) {
        let thrown = self.0.world().resource::<Thrown>();
        (thrown.hits, thrown.breaks)
    }

    /// Centers of the fragments still alive.
    fn debris(&mut self) -> Vec<Vec3> {
        let world = self.0.world_mut();
        world
            .query_filtered::<&Transform, With<Debris>>()
            .iter(world)
            .map(|transform| transform.translation)
            .collect()
    }
}

/// A continuous press removes zero-hardness grass immediately and gives each subsequent block its own duration.
#[test]
fn held_mining_uses_game_time_and_each_new_targets_hardness() {
    for hz in [16, 64] {
        let mut scene = Scene::new(hz);
        scene.place(FRONT - IVec3::Y, "dirt");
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

/// Ore drops only for the pickaxe: a bare hand takes the vanilla slow no-drop time (3 x 5 s) and
/// leaves nothing; the pickaxe breaks it in a quarter of the harvesting time (3 x 1.5 / 4 s)
/// and drops raw iron. On dirt, which its tag does not hold, the pickaxe is only a hand.
#[test]
fn ore_drops_only_for_the_pickaxe_and_breaks_at_its_speed() {
    let hz = 16;
    for (slot, kind, frames, drop) in [
        (1, "iron_ore", hz * 15, None),
        (0, "iron_ore", hz * 9 / 8, Some("raw_iron")),
        (0, "dirt", hz * 3 / 4, Some("dirt")),
    ] {
        let mut scene = Scene::new(hz);
        scene.hold(slot);
        let original = scene.place(FRONT, kind);
        scene.press();
        scene.frames(frames - 1);
        assert_eq!(scene.block(FRONT), original, "{kind} in slot {slot}");
        scene.frames(1);
        assert_eq!(scene.block(FRONT), BlockId::AIR, "{kind} in slot {slot}");
        let expected: Vec<Item> = drop
            .map(|name| common::item(&scene.0, name))
            .into_iter()
            .collect();
        assert_eq!(scene.drops(), expected, "{kind} in slot {slot}");
    }
}

/// A wooden pickaxe is too weak for iron ore, like vanilla `incorrect_for_wooden_tool`: it
/// still mines at its own speed, with the slow no-drop time (3 x 5 / 2 s), and leaves
/// nothing.
#[test]
fn a_wooden_pickaxe_mines_iron_ore_without_a_drop() {
    let hz = 16;
    let mut scene = Scene::new(hz);
    let wooden = common::item(&scene.0, "wooden_pickaxe");
    assert!(
        scene
            .0
            .world_mut()
            .resource_mut::<Inventory>()
            .collect_one(wooden)
    );
    scene.hold(0);
    let ore = scene.place(FRONT, "iron_ore");
    scene.press();
    scene.frames(hz * 15 / 2 - 1);
    assert_eq!(scene.block(FRONT), ore);
    scene.frames(1);
    assert_eq!(scene.block(FRONT), BlockId::AIR);
    assert!(scene.drops().is_empty());
}

/// Each block that takes time to break wears the pickaxe by one use, even dirt, which its tag
/// does not hold; grass, which breaks on contact, does not. The last use breaks the pickaxe,
/// like vanilla `hurtAndBreak`, and leaves the hand empty.
#[test]
fn mining_wears_the_pickaxe_until_it_breaks() {
    let mut scene = Scene::new(16);
    scene.hold(0);
    scene.place(FRONT - IVec3::Y, "dirt");
    let mine = |scene: &mut Scene, kind: &str| {
        scene.place(FRONT, kind);
        scene.press();
        for _ in 0..16 * 10 {
            if scene.block(FRONT) == BlockId::AIR {
                break;
            }
            scene.frames(1);
        }
        scene.release();
        assert_eq!(scene.block(FRONT), BlockId::AIR, "{kind} never broke");
        let inventory = scene.0.world().resource::<Inventory>();
        inventory.stack(0).map(|stack| stack.components.damage)
    };
    assert_eq!(mine(&mut scene, "dirt"), Some(1));
    assert_eq!(mine(&mut scene, "tall_grass"), Some(1));
    assert_eq!(mine(&mut scene, "stone"), Some(2));
    let worn = scene
        .0
        .world_mut()
        .resource_mut::<Inventory>()
        .slots
        .wear(0, 128);
    assert!(!worn, "130 of 131 uses leave one");
    assert_eq!(mine(&mut scene, "stone"), None);
}

/// Switching tools mid-way restarts the clock, even when switching straight back.
#[test]
fn switching_items_restarts_the_attempt() {
    let hz = 16;
    let mut scene = Scene::new(hz);
    scene.hold(0);
    let ore = scene.place(FRONT, "iron_ore");
    scene.press();
    scene.frames(10);
    scene.hold(1);
    scene.frames(1);
    scene.hold(0);
    // The pickaxe's 18 frames count again from this frame, 30 frames after the press.
    scene.frames(18);
    assert_eq!(scene.block(FRONT), ore);
    scene.frames(1);
    assert_eq!(scene.block(FRONT), BlockId::AIR);
    assert_eq!(scene.drops(), [common::item(&scene.0, "raw_iron")]);
}

/// Holding throws a round of chips every 0.2 s of game time; releasing stops new rounds and old chips expire.
#[test]
fn held_mining_throws_chips_until_release() {
    let mut scene = Scene::new(64);
    scene.count_debris();
    scene.place(FRONT, "stone");
    scene.press();
    assert_eq!(scene.thrown(), (1, 0));
    assert_eq!(scene.debris().len(), 2);
    // Rounds follow at 13 and 26 frames of 1/64 s; the next is due at 39.
    scene.frames(31);
    assert_eq!(scene.thrown(), (3, 0));
    scene.release();
    scene.frames(64);
    assert_eq!(scene.thrown(), (3, 0));
    assert!(scene.debris().is_empty());
}

/// A broken block bursts into 64 fragments that land on the floor instead of passing through it, then expire.
#[test]
fn breaking_bursts_fragments_that_land_and_expire() {
    let mut scene = Scene::new(64);
    scene.count_debris();
    // Zero hardness breaks on the press itself, without a round of chips. The grass stands
    // on dirt, so fragments land on its top or on the floor around it.
    scene.place(FRONT - IVec3::Y, "dirt");
    scene.place(FRONT, "tall_grass");
    scene.press();
    assert_eq!(scene.thrown(), (0, 1));
    assert_eq!(scene.debris().len(), 64);
    scene.release();
    scene.frames(40);
    let alive = scene.debris();
    // The floor's top is y = 0, and every fragment is one 1/16-block texel across.
    assert!(alive.iter().all(|p| p.y >= 0.031), "{alive:?}");
    assert!(alive.iter().any(|p| p.y < 0.1), "none landed: {alive:?}");
    scene.frames(48);
    assert!(scene.debris().is_empty());
}

/// Chips leave from the struck point, and a broken slab bursts only where the slab was.
#[test]
fn debris_follows_the_struck_point_and_block_outline() {
    let mut scene = Scene::new(64);
    scene.count_debris();
    // The eye-level ray meets the slab's south side at z = 3, above its open lower half.
    scene.place(FRONT, "slab");
    scene.press();
    let point = scene
        .0
        .world()
        .resource::<Target>()
        .0
        .expect("slab in reach")
        .point;
    let chips = scene.debris();
    // Within the spread along the face, after at most one frame of flight.
    assert!(
        chips.iter().all(|p| p.distance(point) < 0.25),
        "{point} {chips:?}"
    );
    for _ in 0..64 {
        if scene.thrown().1 == 1 {
            break;
        }
        scene.frames(1);
    }
    assert_eq!(scene.thrown().1, 1, "the slab breaks within a second");
    // Chips fly south of the face; fragments start inside the emptied cell.
    let fragments: Vec<Vec3> =
        scene.debris().into_iter().filter(|p| p.z < 3.).collect();
    assert_eq!(fragments.len(), 64);
    // The upper half spans y = 1.5..2; one frame of flight moves a fragment under 0.1 blocks.
    assert!(fragments.iter().all(|p| p.y > 1.4), "{fragments:?}");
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
    scene.place(FRONT - IVec3::Y, "dirt");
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
            .collect_one(Item::new(log, 64))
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
    scene.place(behind - IVec3::Y, "dirt");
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
