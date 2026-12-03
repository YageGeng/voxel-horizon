//! The selected hotbar item shown under both right-hand grips.

mod common;

use std::sync::Arc;

use bevy::prelude::*;
use voxel_assets::{Blocks, Items};
use voxel_block::{DisplayTransform, ItemDisplay};
use voxel_player::{
    HeldModel, HotbarSelection, Inventory, Item, ItemStack, RightHandGrip,
    TransferAmount,
};
use voxel_render::{VoxelMaterial, VoxelMaterials};
use voxel_world::ItemPose;

/// Poses that tell the two hands apart.
fn display() -> ItemDisplay {
    ItemDisplay {
        first_person: DisplayTransform {
            scale: Vec3::splat(0.5),
            ..default()
        },
        third_person: DisplayTransform {
            translation: Vec3::X,
            ..default()
        },
        ..default()
    }
}

/// A headless player with renderable items, a pickaxe in slot 0, stone in slot 1 and both grips.
fn scene() -> (App, Entity, Entity) {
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
    let first = app.world_mut().spawn(RightHandGrip::FirstPerson).id();
    let third = app.world_mut().spawn(RightHandGrip::ThirdPerson).id();
    app.update();
    (app, first, third)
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

/// Each grip shows the selected item in its own pose and empties with an empty slot.
#[test]
fn grips_follow_the_selected_hotbar_item() {
    let (mut app, first, third) = scene();
    let (pick, stone) = (
        common::item(&app, "stone_pickaxe"),
        common::item(&app, "stone"),
    );
    assert_eq!(
        held(&mut app, first),
        [(pick, display().first_person.pose())]
    );
    assert_eq!(
        held(&mut app, third),
        [(pick, display().third_person.pose())]
    );
    select(&mut app, 1);
    assert_eq!(held(&mut app, first).first().map(|h| h.0), Some(stone));
    assert_eq!(held(&mut app, third).len(), 1);
    select(&mut app, 2);
    assert!(held(&mut app, first).is_empty());
    assert!(held(&mut app, third).is_empty());
}

/// Removing the selected stack, as a throw or drag does, empties both hands at once.
#[test]
fn throwing_the_selected_pickaxe_empties_the_hand() {
    let (mut app, first, third) = scene();
    let thrown = app
        .world_mut()
        .resource_mut::<Inventory>()
        .slots
        .take(0, TransferAmount::Stack);
    assert!(thrown.is_some());
    app.update();
    assert!(held(&mut app, first).is_empty());
    assert!(held(&mut app, third).is_empty());
}

/// A stack the loaded pack does not know shows nothing instead of failing.
#[test]
fn unknown_held_item_shows_nothing() {
    let (mut app, first, _) = scene();
    let mut bag = app.world_mut().resource_mut::<Inventory>();
    bag.slots.take(0, TransferAmount::Stack);
    assert_eq!(
        bag.slots.insert(ItemStack {
            item: Item::new(999, 1),
            count: 1
        }),
        0
    );
    app.update();
    assert!(held(&mut app, first).is_empty());
}
