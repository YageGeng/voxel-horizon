//! The selected hotbar item shown in the avatar's right hand, the same in every view.

mod common;

use std::sync::Arc;

use bevy::prelude::*;
use voxel_assets::{Blocks, Items};
use voxel_block::{DisplayTransform, ItemDisplay};
use voxel_player::{
    CameraMode, HeldModel, HotbarSelection, Inventory, Item, ItemStack,
    PlayerView, RightHandGrip, TransferAmount,
};
use voxel_render::{VoxelMaterial, VoxelMaterials};
use voxel_world::ItemPose;

/// The hand's pose, recognisable by its translation.
fn display() -> ItemDisplay {
    ItemDisplay {
        hand: DisplayTransform {
            translation: Vec3::X,
            ..default()
        },
        ..default()
    }
}

/// A headless player with renderable items, a pickaxe in slot 0, stone in slot 1 and a grip.
fn scene() -> (App, Entity) {
    let mut app = common::player_app(true);
    app.init_asset::<Mesh>().init_asset::<VoxelMaterial>();
    app.insert_resource(VoxelMaterials {
        solid: Handle::default(),
        cutout: Handle::default(),
        translucent: Handle::default(),
    });
    let blocks = Arc::clone(&app.world().resource::<Blocks>().0);
    app.insert_resource(Items(Arc::new(common::pickaxe_items(
        &blocks,
        display(),
    ))));
    let (pick, stone) = (
        common::item(&app, "stone_pickaxe"),
        common::item(&app, "stone"),
    );
    let mut bag = app.world_mut().resource_mut::<Inventory>();
    assert!(bag.collect_one(pick) && bag.collect_one(stone));
    let grip = app.world_mut().spawn(RightHandGrip).id();
    app.update();
    (app, grip)
}

/// Held models under `grip`, with their local transforms.
fn held(app: &mut App, grip: Entity) -> Vec<(Item, Transform)> {
    let world = app.world_mut();
    world
        .query::<(&HeldModel, &Transform, &ChildOf)>()
        .iter(world)
        .filter(|(_, _, parent)| parent.parent() == grip)
        .map(|(model, transform, _)| (model.0, *transform))
        .collect()
}

/// Selects hotbar slot `index` and advances one frame.
fn select(app: &mut App, index: usize) {
    *app.world_mut().resource_mut::<HotbarSelection>() =
        HotbarSelection::new(index).expect("hotbar slot");
    app.update();
}

/// Sets the player's perspective and advances one frame.
fn view(app: &mut App, view: PlayerView) {
    *app.world_mut().resource_mut::<PlayerView>() = view;
    app.update();
}

/// The grip shows the selected item in the view's pose and empties with an empty slot.
#[test]
fn grip_follows_the_selected_hotbar_item() {
    let (mut app, grip) = scene();
    let (pick, stone) = (
        common::item(&app, "stone_pickaxe"),
        common::item(&app, "stone"),
    );
    assert_eq!(held(&mut app, grip), [(pick, display().hand.pose())]);
    select(&mut app, 1);
    assert_eq!(held(&mut app, grip).first().map(|h| h.0), Some(stone));
    select(&mut app, 2);
    assert!(held(&mut app, grip).is_empty());
}

/// First person looks at the same hand, so every view and camera shows the one hand pose.
#[test]
fn grip_pose_ignores_the_view() {
    let (mut app, grip) = scene();
    let pick = common::item(&app, "stone_pickaxe");
    let pose = display().hand.pose();
    for target in [PlayerView::Rear, PlayerView::First] {
        view(&mut app, target);
        assert_eq!(held(&mut app, grip), [(pick, pose)], "{target:?}");
    }
    *app.world_mut().resource_mut::<CameraMode>() = CameraMode::Spectator;
    app.update();
    assert_eq!(held(&mut app, grip), [(pick, pose)]);
}

/// Toggling the view on consecutive frames never duplicates or loses the held model.
#[test]
fn rapid_view_toggles_keep_one_model() {
    let (mut app, grip) = scene();
    for target in [PlayerView::Rear, PlayerView::First, PlayerView::Rear] {
        view(&mut app, target);
        assert_eq!(held(&mut app, grip).len(), 1, "{target:?}");
    }
}

/// Removing the selected stack, as a throw or drag does, empties the hand.
#[test]
fn throwing_the_selected_pickaxe_empties_the_hand() {
    let (mut app, grip) = scene();
    let thrown = app
        .world_mut()
        .resource_mut::<Inventory>()
        .slots
        .take(0, TransferAmount::Stack);
    assert!(thrown.is_some());
    app.update();
    assert!(held(&mut app, grip).is_empty());
}

/// A stack the loaded pack does not know shows nothing instead of failing.
#[test]
fn unknown_held_item_shows_nothing() {
    let (mut app, grip) = scene();
    let mut bag = app.world_mut().resource_mut::<Inventory>();
    bag.slots.take(0, TransferAmount::Stack);
    assert_eq!(bag.slots.insert(ItemStack::new(Item::new(999, 1), 1)), 0);
    app.update();
    assert!(held(&mut app, grip).is_empty());
}
