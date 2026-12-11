//! The selected hotbar item shown in the avatar's right hand and the off hand's in its left,
//! the same in every view.

mod common;

use std::sync::Arc;

use bevy::input::ButtonState;
use bevy::input::mouse::MouseButtonInput;
use bevy::prelude::*;
use voxel_assets::{Blocks, Items};
use voxel_avatar::{AvatarPlugin, FirstPersonGrip, HandGrip, HeldModel};
use voxel_block::{DisplayTransform, ItemDisplay};
use voxel_player::{
    CameraMode, Hand, HotbarSelection, Inventory, Item, ItemStack, KnapCore,
    Player, PlayerCamera, PlayerView, TransferAmount,
};
use voxel_render::{HandLight, HeldLight, VoxelMaterial, VoxelMaterials};
use voxel_scene::ItemPose;

/// The hands' poses, each recognisable by its translation.
fn display() -> ItemDisplay {
    ItemDisplay {
        third_person: DisplayTransform {
            translation: Vec3::X,
            ..default()
        },
        first_person: DisplayTransform {
            translation: Vec3::Y,
            ..default()
        },
        ..default()
    }
}

/// A headless player with renderable items, a pickaxe in slot 0, stone in slot 1 and a grip.
fn scene() -> (App, Entity) {
    let mut app = common::player_app_unstarted();
    app.init_asset::<Mesh>()
        .init_asset::<VoxelMaterial>()
        .init_resource::<VoxelMaterials>()
        .add_plugins(AvatarPlugin);
    app.update();
    let blocks = Arc::clone(&app.world().resource::<Blocks>().0);
    app.insert_resource(Items(Arc::new(common::pickaxe_items(
        &blocks,
        display(),
    ))));
    let (pick, stone) = (
        common::item(&app, "stone_pickaxe"),
        common::item(&app, "stone"),
    );
    let mut bag = common::inventory_mut(&mut app);
    assert!(bag.collect_one(pick) && bag.collect_one(stone));
    let grip = app.world_mut().spawn(HandGrip(Hand::Main)).id();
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
    let player = common::local_player(app.world());
    *app.world_mut()
        .get_mut::<HotbarSelection>(player)
        .expect("local hotbar selection") =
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
    assert_eq!(
        held(&mut app, grip),
        [(pick, display().third_person.pose())]
    );
    select(&mut app, 1);
    assert_eq!(held(&mut app, grip).first().map(|h| h.0), Some(stone));
    select(&mut app, 2);
    assert!(held(&mut app, grip).is_empty());
}

/// A grip's pose depends only on which arms it belongs to, never on the view or camera.
#[test]
fn grip_pose_ignores_the_view() {
    let (mut app, grip) = scene();
    let pick = common::item(&app, "stone_pickaxe");
    let pose = display().third_person.pose();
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
    let thrown = common::inventory_mut(&mut app)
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
    let mut bag = common::inventory_mut(&mut app);
    bag.slots.take(0, TransferAmount::Stack);
    assert_eq!(bag.slots.insert(ItemStack::new(Item::new(999, 1), 1)), 0);
    app.update();
    assert!(held(&mut app, grip).is_empty());
}

/// Each grip shows its own hand's item, the left in the mirror of the right's pose.
#[test]
fn each_hand_shows_its_item() {
    let (mut app, main) = scene();
    // Sticks share the pickaxe's display, so the mirror shows in the pose.
    let (pick, stick) = (
        common::item(&app, "stone_pickaxe"),
        common::item(&app, "stick"),
    );
    let off = app.world_mut().spawn(HandGrip(Hand::Off)).id();
    app.update();
    assert!(held(&mut app, off).is_empty(), "an empty off hand");
    let mut bag = common::inventory_mut(&mut app);
    let offhand = Inventory::OFFHAND..Inventory::SLOTS;
    assert_eq!(
        bag.slots.insert_within(offhand, ItemStack::new(stick, 3)),
        0
    );
    app.update();
    assert_eq!(
        held(&mut app, main),
        [(pick, display().third_person.pose())]
    );
    assert_eq!(
        held(&mut app, off),
        [(stick, display().third_person.mirrored().pose())]
    );
}

/// The first-person arms' grips hold items in the first-person pose, mirrored in the left.
#[test]
fn first_person_grips_take_the_first_person_pose() {
    let (mut app, _) = scene();
    let (pick, stick) = (
        common::item(&app, "stone_pickaxe"),
        common::item(&app, "stick"),
    );
    let [main, off] = [Hand::Main, Hand::Off].map(|hand| {
        app.world_mut()
            .spawn((HandGrip(hand), FirstPersonGrip))
            .id()
    });
    let offhand = Inventory::OFFHAND..Inventory::SLOTS;
    let mut bag = common::inventory_mut(&mut app);
    assert_eq!(
        bag.slots.insert_within(offhand, ItemStack::new(stick, 3)),
        0
    );
    app.update();
    assert_eq!(
        held(&mut app, main),
        [(pick, display().first_person.pose())]
    );
    assert_eq!(
        held(&mut app, off),
        [(stick, display().first_person.mirrored().pose())]
    );
}

/// Using up the off hand's last item drops its model; the right hand keeps its own.
#[test]
fn emptied_offhand_drops_its_model() {
    let (mut app, main) = scene();
    let stick = common::item(&app, "stick");
    let off = app.world_mut().spawn(HandGrip(Hand::Off)).id();
    let mut bag = common::inventory_mut(&mut app);
    let offhand = Inventory::OFFHAND..Inventory::SLOTS;
    assert_eq!(
        bag.slots.insert_within(offhand, ItemStack::new(stick, 1)),
        0
    );
    app.update();
    assert_eq!(held(&mut app, off).len(), 1);
    common::inventory_mut(&mut app)
        .slots
        .take_one(Inventory::OFFHAND);
    app.update();
    assert!(held(&mut app, off).is_empty());
    assert_eq!(held(&mut app, main).len(), 1);
}

/// Held models light from the player, never from the wall or block the hand reaches into.
#[test]
fn held_models_light_from_the_player() {
    let (mut app, grip) = scene();
    let world = app.world_mut();
    let player = world
        .query_filtered::<Entity, With<voxel_player::Player>>()
        .single(world)
        .expect("one player");
    let lights: Vec<_> = world
        .query::<(&voxel_scene::LightFrom, &ChildOf)>()
        .iter(world)
        .filter(|(_, parent)| parent.parent() == grip)
        .map(|(light, _)| light.0)
        .collect();
    assert_eq!(lights, [player]);
}

/// A player of [`scene`] with flint in the selected slot and `off` flint in the off hand,
/// both hands gripping and the eyes on the sky, knapping recipe `recipe`.
fn knapping(off: u8, recipe: usize) -> (App, Entity) {
    let (mut app, _) = scene();
    app.init_asset::<StandardMaterial>().init_asset::<Image>();
    let flint = common::item(&app, "flint");
    let mut bag = common::inventory_mut(&mut app);
    bag.slots = [
        (0, ItemStack::new(flint, 2)),
        (Inventory::OFFHAND, ItemStack::new(flint, off)),
    ]
    .into_iter()
    .collect();
    let off_grip = app.world_mut().spawn(HandGrip(Hand::Off)).id();
    common::place_player(&mut app, Vec3::new(0.5, 0., 0.5));
    let world = app.world_mut();
    world
        .query_filtered::<&mut voxel_player::Look, With<voxel_player::Player>>()
        .single_mut(world)
        .expect("one player")
        .pitch = 1.2;
    app.update();
    for state in [ButtonState::Pressed, ButtonState::Released] {
        app.world_mut().write_message(MouseButtonInput {
            button: MouseButton::Right,
            state,
            window: Entity::PLACEHOLDER,
        });
        app.update();
    }
    common::press(&mut app, &format!("Knapping recipe {recipe}"));
    app.update();
    (app, off_grip)
}

/// Knapping cores, which hang in front of the eyes.
fn cores(app: &mut App) -> usize {
    let world = app.world_mut();
    world
        .query_filtered::<(), With<KnapCore>>()
        .iter(world)
        .count()
}

/// While striking, the off hand's flint model gives way to the flake being worked.
#[test]
fn striking_swaps_the_off_hand_for_the_core() {
    let (mut app, off) = knapping(3, 0);
    assert!(held(&mut app, off).is_empty(), "the flint model gives way");
    let world = app.world_mut();
    let parent = world
        .query_filtered::<&ChildOf, With<KnapCore>>()
        .single(world)
        .expect("one flake")
        .parent();
    let camera = world
        .query_filtered::<Entity, With<PlayerCamera>>()
        .single(world)
        .expect("one player camera");
    assert_eq!(parent, camera, "the flake hangs from the camera");
}

/// Spending the last flint on a finished flake leaves the hand empty, with no flake left.
#[test]
fn finished_core_leaves_the_hand() {
    let (mut app, off) = knapping(1, 1);
    assert_eq!(cores(&mut app), 1);
    app.world_mut().trigger(voxel_player::KnapCell::Click(99));
    for _ in 0..20 {
        app.update();
    }
    let world = app.world();
    let player = common::local_player(world);
    assert!(
        !world
            .get::<voxel_player::Knapping>(player)
            .unwrap()
            .is_active()
    );
    assert_eq!(cores(&mut app), 0);
    assert!(held(&mut app, off).is_empty());
}

/// Puts a torch in the main hand: it lands in slot 2 and moves into the selected slot 0.
fn hold_torch(app: &mut App) {
    let torch = common::item(app, "torch");
    let mut bag = common::inventory_mut(app);
    assert!(bag.collect_one(torch));
    common::swap_slots(&mut bag, 0, 2);
    app.update();
}

/// A torch in the main hand lights with the torch block's level and color; a pickaxe and
/// an empty off hand give no light, and hands without light publish no light at all.
#[test]
fn held_light_comes_from_placeable_light_blocks() {
    let (mut app, _) = scene();
    assert_eq!(
        *app.world().resource::<HeldLight>(),
        HeldLight::default(),
        "pickaxe"
    );
    hold_torch(&mut app);
    let light = *app.world().resource::<HeldLight>();
    assert_eq!(light.main.level, 14.);
    assert_eq!(light.main.color, Vec3::new(1.0, 0.55, 0.25));
    assert_eq!(light.off, HandLight::default());
}

/// Held light shines from the player's chest height in first and third person alike,
/// never from the camera behind the player.
#[test]
fn held_light_origin_follows_the_player_not_the_camera() {
    let (mut app, _) = scene();
    hold_torch(&mut app);
    for view in [PlayerView::First, PlayerView::Rear] {
        app.insert_resource(view);
        app.update();
        app.update();
        let world = app.world_mut();
        let player = world
            .query_filtered::<&GlobalTransform, With<Player>>()
            .single(world)
            .expect("one player")
            .translation();
        let origin = world.resource::<HeldLight>().origin;
        let expected = player + Vec3::Y * (Player::EYE_HEIGHT - 0.7);
        assert!(
            origin.abs_diff_eq(expected, 1e-4),
            "{view:?}: origin {origin}, expected {expected}"
        );
    }
}
