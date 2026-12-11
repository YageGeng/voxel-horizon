//! A new survival world starts empty, and returning players keep the inventory they saved.
mod common;

use std::path::Path;
use std::sync::Arc;

use bevy::prelude::*;
use voxel_assets::Blocks;
use voxel_player::{
    HotbarSelection, Inventory, ItemStack, Look, Player, PlayerCamera,
    PlayerView, SpectatorCamera, ViewToRestore,
};
use voxel_state::GameState;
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
        let mut inventory = app.world_mut().resource_mut::<Inventory>();
        assert!(inventory.collect_one(pick));
        assert_eq!(inventory.stack(0), Some(ItemStack::new(pick, 1)));
        common::place_player(&mut app, Vec3::new(3.5, 0.0, 4.5));
        let world = app.world_mut();
        let mut looks = world.query_filtered::<&mut Look, With<Player>>();
        *looks.single_mut(world).expect("one player") = Look {
            yaw: 1.0,
            pitch: -0.3,
        };
        *world.resource_mut::<HotbarSelection>() =
            HotbarSelection::new(4).expect("hotbar slot");
        *world.resource_mut::<PlayerView>() = PlayerView::Rear;
        let dirt = common::item(&app, "dirt");
        let mut inventory = app.world_mut().resource_mut::<Inventory>();
        assert_eq!(inventory.slots.insert(ItemStack::new(dirt, 7)), 0);
        assert!(!inventory.slots.wear(0, 12));
        app.update();
        let feet = common::feet(&mut app);
        let mut inventory = app.world_mut().resource_mut::<Inventory>();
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
    let inventory = app.world().resource::<Inventory>();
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
    assert_eq!(app.world().resource::<HotbarSelection>().index(), 4);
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
    let mut inventory = app.world_mut().resource_mut::<Inventory>();
    assert!(
        inventory.slots.as_ref().iter().all(Option::is_none),
        "a new survival world starts with both hands and the bag empty"
    );
    assert!(inventory.collect_one(pick));
    common::place_player(&mut app, Vec3::new(3.5, 0.0, 4.5));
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
    let inventory = app.world().resource::<Inventory>();
    assert!((0..Inventory::SLOTS).all(|slot| inventory.stack(slot).is_none()));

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
        app.world().resource::<Inventory>().stack(0),
        Some(ItemStack::new(pick, 1))
    );
    std::fs::remove_dir_all(&dir).expect("cleanup");
}
