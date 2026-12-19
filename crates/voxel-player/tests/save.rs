//! A new survival world starts empty, and returning players keep the inventory they saved.
mod common;

use std::path::Path;
use std::sync::Arc;

use bevy::prelude::*;
use voxel_assets::Blocks;
use voxel_core::GameState;
use voxel_player::{
    HotbarSelection, Inventory, ItemStack, Look, Player, PlayerCamera,
    PlayerView, SpectatorCamera, ViewToRestore,
};
use voxel_world::{Generator, Level, SaveWorld, WorldSave};

/// Opens or creates a world.
fn app(dir: &Path) -> App {
    let mut app =
        common::player_app_unstarted(true, common::registry(), |_| {});
    let registry = Arc::clone(&app.world().resource::<Blocks>().0);
    let save = if dir.join("level.json").exists() {
        WorldSave::open(dir.to_path_buf(), registry)
    } else {
        let level = Level::builder().name("player".into()).seed(3).build();
        WorldSave::create(dir.to_path_buf(), &level, registry)
    };
    app.insert_resource(save.expect("world opens"));
    app.update();
    app
}

/// The player's view direction.
fn look(app: &mut App) -> Look {
    let world = app.world_mut();
    let mut looks = world.query_filtered::<&Look, With<Player>>();
    *looks.single(world).expect("one player")
}

/// Position, view, hotbar and inventory, with the pickaxe's wear, survive a new session. A
/// stack carried in a menu and the crafting grid's at saving return to the bag.
#[test]
fn the_player_comes_back_as_they_left() {
    let dir = std::env::temp_dir()
        .join(format!("voxel-player-save-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let feet = {
        let mut app = app(&dir);
        let pick = common::item(&app, "stone_pickaxe");
        let mut inventory = common::inventory_mut(&mut app);
        assert!(inventory.collect_one(pick));
        assert_eq!(inventory.stack(0), Some(ItemStack::new(pick, 1)));
        common::place_player(&mut app, Vec3::new(3.5, common::FEET, 4.5));
        let world = app.world_mut();
        let mut looks = world.query_filtered::<&mut Look, With<Player>>();
        *looks.single_mut(world).expect("one player") = Look {
            yaw: 1.0,
            pitch: -0.3,
        };
        *common::local_component_mut::<HotbarSelection>(&mut app) =
            HotbarSelection::new(4).expect("hotbar slot");
        *app.world_mut().resource_mut::<PlayerView>() = PlayerView::Rear;
        let dirt = common::item(&app, "dirt");
        let mut inventory = common::inventory_mut(&mut app);
        assert_eq!(inventory.slots.insert(ItemStack::new(dirt, 7)), 0);
        assert!(!inventory.slots.wear(0, 12));
        app.update();
        let feet = common::feet(&mut app);
        let mut inventory = common::inventory_mut(&mut app);
        inventory.carried = Some(ItemStack::new(dirt, 3));
        let offhand = Inventory::OFFHAND..Inventory::SLOTS;
        assert_eq!(
            inventory
                .slots
                .insert_within(offhand, ItemStack::new(dirt, 2)),
            0
        );
        inventory.crafting =
            [(4, ItemStack::new(dirt, 2))].into_iter().collect();
        app.world_mut().trigger(SaveWorld { wait: true });
        feet
    };
    let mut app = app(&dir);
    let (pick, dirt) = (
        common::item(&app, "stone_pickaxe"),
        common::item(&app, "dirt"),
    );
    let inventory = common::inventory(&app);
    let worn = inventory.stack(0).expect("the pickaxe came back");
    assert_eq!((worn.item, worn.components.damage), (pick, 12));
    assert_eq!(inventory.stack(1), Some(ItemStack::new(dirt, 12)));
    assert_eq!(inventory.carried, None);
    assert_eq!(inventory.crafting, voxel_inventory::Container::default());
    assert!(
        (2..Inventory::STORAGE.end).all(|slot| inventory.stack(slot).is_none())
    );
    assert_eq!(
        inventory.stack(Inventory::OFFHAND),
        Some(ItemStack::new(dirt, 2)),
        "the off hand survives a save"
    );
    assert_eq!(common::local_component::<HotbarSelection>(&app).index(), 4);
    assert_eq!(*app.world().resource::<PlayerView>(), PlayerView::Rear);
    assert!(common::feet(&mut app).distance(feet) < 0.01);
    let look = look(&mut app);
    assert!((look.yaw - 1.0).abs() < 1e-6 && (look.pitch + 0.3).abs() < 1e-6);
    std::fs::remove_dir_all(&dir).expect("cleanup");
}

/// A screen that turned the camera to face the player saves the view from before it opened.
#[test]
fn saving_keeps_the_view_before_the_screen() {
    let dir = std::env::temp_dir()
        .join(format!("voxel-player-save-view-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    {
        let mut app = app(&dir);
        let world = app.world_mut();
        world.insert_resource(ViewToRestore(Some(PlayerView::Rear)));
        *world.resource_mut::<PlayerView>() = PlayerView::Front;
        app.update();
        app.world_mut().trigger(SaveWorld { wait: true });
    }
    let app = app(&dir);
    assert_eq!(*app.world().resource::<PlayerView>(), PlayerView::Rear);
    std::fs::remove_dir_all(&dir).expect("cleanup");
}

/// Number of entities in the app with component `C`.
fn count<C: Component>(app: &mut App) -> usize {
    let world = app.world_mut();
    world.query_filtered::<(), With<C>>().iter(world).count()
}

/// Leaving for the title screen takes the player and both cameras away and empties the
/// inventory; entering again brings back one player where they left, with their items.
#[test]
fn the_player_leaves_for_the_title_and_returns_once() {
    let dir = std::env::temp_dir()
        .join(format!("voxel-player-return-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut app = app(&dir);
    let pick = common::item(&app, "stone_pickaxe");
    let mut inventory = common::inventory_mut(&mut app);
    assert!(
        inventory.slots.as_ref().iter().all(Option::is_none),
        "a new survival world starts with both hands and the bag empty"
    );
    assert!(inventory.collect_one(pick));
    common::place_player(&mut app, Vec3::new(3.5, common::FEET, 4.5));
    app.update();
    let feet = common::feet(&mut app);
    app.world_mut().trigger(SaveWorld { wait: true });
    app.world_mut()
        .resource_mut::<NextState<GameState>>()
        .set(GameState::Title);
    app.update();
    assert_eq!(count::<Player>(&mut app), 0);
    assert_eq!(count::<PlayerCamera>(&mut app), 0);
    assert_eq!(count::<SpectatorCamera>(&mut app), 0);

    let registry = Arc::clone(&app.world().resource::<Blocks>().0);
    let pack = app.world().resource::<Generator>().clone();
    WorldSave::open(dir.clone(), registry)
        .expect("world opens")
        .enter(&mut app.world_mut().commands(), &pack)
        .expect("world enters");
    app.world_mut().flush();
    for _ in 0..3 {
        app.update();
    }
    assert_eq!(count::<Player>(&mut app), 1);
    assert_eq!(count::<SpectatorCamera>(&mut app), 1);
    assert!(common::feet(&mut app).distance(feet) < 0.01);
    let pick = common::item(&app, "stone_pickaxe");
    assert_eq!(
        common::inventory(&app).stack(0),
        Some(ItemStack::new(pick, 1))
    );
    std::fs::remove_dir_all(&dir).expect("cleanup");
}

/// Two players keep independent controls and possessions, and each gets a save record.
#[test]
fn players_keep_separate_inputs_cameras_and_save_records() {
    use bevy::input::{ButtonState, mouse::MouseMotion};
    use voxel_player::{
        LocalIdentity, MoveIntent, PhysicsPos, PlayerId, PlayerIdentity,
    };
    use voxel_world::{StreamingSet, VoxelWorldPlugin};

    let dir = std::env::temp_dir()
        .join(format!("voxel-player-isolation-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut app = common::player_app_prepared(
        true,
        common::registry_with_chest("chest"),
        |_| {},
        |app| {
            app.add_plugins(VoxelWorldPlugin);
            // Keep the fixture's hand-placed floor while using the real save observers.
            app.configure_sets(
                Update,
                (
                    StreamingSet::Plan,
                    StreamingSet::Dispatch,
                    StreamingSet::Collect,
                    StreamingSet::Apply,
                )
                    .run_if(|| false),
            );
        },
    );
    let registry = Arc::clone(&app.world().resource::<Blocks>().0);
    let level = Level::builder().name("isolation".into()).seed(3).build();
    app.insert_resource(
        WorldSave::create(dir.clone(), &level, registry).unwrap(),
    );

    // A player already in the world must not prevent the local player from spawning.
    let alice = PlayerId::new("alice").unwrap();
    let remote_feet = Vec3::new(9.5, common::FEET, 5.5);
    let remote = app
        .world_mut()
        .spawn((
            Player,
            PlayerIdentity(alice.clone()),
            PhysicsPos {
                prev: remote_feet,
                curr: remote_feet,
            },
            Look {
                yaw: 0.7,
                pitch: 0.1,
            },
            Transform::default(),
        ))
        .id();
    app.update();
    let local = common::local_player(app.world());
    let local_feet = Vec3::new(2.5, common::FEET, 5.5);
    common::place_player(&mut app, local_feet);
    let stone = common::item(&app, "stone");
    let dirt = common::item(&app, "dirt");
    assert!(common::inventory_mut(&mut app).collect_one(stone));
    let mut alice_entity = app.world_mut().entity_mut(remote);
    assert!(
        alice_entity
            .get_mut::<Inventory>()
            .unwrap()
            .collect_one(dirt)
    );
    alice_entity.insert(HotbarSelection::new(4).unwrap());

    app.insert_resource(PlayerView::Rear);
    common::key(&mut app, KeyCode::KeyW, ButtonState::Pressed);
    common::key(&mut app, KeyCode::Digit3, ButtonState::Pressed);
    app.world_mut().write_message(MouseMotion {
        delta: Vec2::new(40., 20.),
    });
    for _ in 0..8 {
        app.update();
    }
    let world = app.world_mut();
    let local_look = *world.get::<Look>(local).unwrap();
    assert!(local_look.yaw < -0.05 && local_look.pitch < -0.02);
    assert!(
        world.get::<PhysicsPos>(local).unwrap().curr.z < local_feet.z - 0.1
    );
    assert!(
        world.get::<Look>(remote).unwrap().rotation().abs_diff_eq(
            Look {
                yaw: 0.7,
                pitch: 0.1
            }
            .rotation(),
            1e-6,
        )
    );
    assert_eq!(world.get::<MoveIntent>(remote).unwrap().wish, Vec2::ZERO);
    assert!(
        world
            .get::<PhysicsPos>(remote)
            .unwrap()
            .curr
            .distance(remote_feet)
            < 0.01
    );
    assert!(
        world
            .get::<Transform>(remote)
            .unwrap()
            .translation
            .distance(remote_feet)
            < 0.01
    );
    assert_eq!(world.get::<HotbarSelection>(local).unwrap().index(), 2);
    assert_eq!(world.get::<HotbarSelection>(remote).unwrap().index(), 4);
    assert_eq!(
        world.get::<Inventory>(local).unwrap().stack(0),
        Some(ItemStack::new(stone, 1))
    );
    assert_eq!(
        world.get::<Inventory>(remote).unwrap().stack(0),
        Some(ItemStack::new(dirt, 1))
    );

    let (camera_parent, camera, lens) = world
        .query_filtered::<(&ChildOf, &Transform, &GlobalTransform), With<PlayerCamera>>()
        .single(world)
        .map(|(parent, camera, lens)| (parent.parent(), *camera, *lens))
        .unwrap();
    assert_eq!(camera_parent, local);
    let feet = world.get::<Transform>(local).unwrap().translation;
    let eye = Vec3::Y * Player::EYE_HEIGHT;
    let rear = local_look.rotation() * (4.5 * Vec3::Z);
    assert!(camera.rotation.abs_diff_eq(local_look.rotation(), 1e-5));
    assert!(lens.translation().distance(feet + eye + rear) < 0.01);

    let spawn = world.resource::<WorldSave>().level().spawn.unwrap();
    world.trigger(SaveWorld { wait: true });
    let level = Level::read(&dir).unwrap();
    assert_eq!(level.spawn, Some(spawn));
    assert!(
        level.starter_chest,
        "the surface chunk for the starter chest is still unloaded"
    );
    for (id, hotbar, item, rear_view) in [
        (voxel_player::PlayerId::local(), 2, "horizon:stone", true),
        (alice.clone(), 4, "horizon:dirt", false),
    ] {
        let path = dir.join("players").join(format!("{}.json", id.as_str()));
        let saved: serde_json::Value =
            serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        assert_eq!(saved["hotbar"], hotbar);
        assert_eq!(saved["inventory"][0]["item"], item);
        assert_eq!(saved["rear_view"], rear_view);
        assert!(
            saved.get("spawn").is_none()
                && saved.get("starter_chest").is_none()
        );
    }
    // Re-enter as Alice to verify that loading follows the configured local identity.
    drop(app);
    let mut app = common::player_app_unstarted(
        true,
        common::registry_with_chest("chest"),
        |_| {},
    );
    let registry = Arc::clone(&app.world().resource::<Blocks>().0);
    app.insert_resource(
        WorldSave::open(dir.clone(), registry).expect("world opens"),
    )
    .insert_resource(LocalIdentity(alice.clone()));
    app.update();
    assert_eq!(common::local_component::<PlayerIdentity>(&app).0, alice,);
    assert_eq!(common::local_component::<HotbarSelection>(&app).index(), 4);
    let dirt = common::item(&app, "dirt");
    assert_eq!(
        common::inventory(&app).stack(0),
        Some(ItemStack::new(dirt, 1))
    );
    assert!(common::feet(&mut app).distance(remote_feet) < 0.01);
    std::fs::remove_dir_all(dir).expect("cleanup");
}
