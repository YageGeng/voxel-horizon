//! Knapping flint in both hands: entering from the sky, picking a recipe, striking cells,
//! finishing, cancelling and saving while knapping.
mod common;

use std::sync::Arc;

use bevy::input::ButtonState;
use bevy::input::mouse::MouseButtonInput;
use bevy::prelude::*;
use voxel_assets::Blocks;
use voxel_player::{
    Inventory, ItemStack, KnapCell, Knapping, Look, Player, PlayerView,
};
use voxel_world::{Level, SaveWorld, WorldSave};

/// The fixed pitch knapping holds the eyes at.
const KNAP_PITCH: f32 = -0.35;

/// A player standing on the floor looking up at the sky, two flint in the selected slot and
/// three in the off hand.
fn scene() -> App {
    let app = common::player_app(true);
    stage(app)
}

/// Stands the player in `app` with the scene's flint, looking at the sky.
fn stage(mut app: App) -> App {
    let flint = common::item(&app, "flint");
    app.world_mut().resource_mut::<Inventory>().slots = [
        (0, ItemStack::new(flint, 2)),
        (Inventory::OFFHAND, ItemStack::new(flint, 3)),
    ]
    .into_iter()
    .collect();
    common::place_player(&mut app, Vec3::new(0.5, 0., 0.5));
    look(&mut app, 1.2);
    frames(&mut app, 4);
    app
}

/// Turns the player's eyes to `pitch`.
fn look(app: &mut App, pitch: f32) {
    let world = app.world_mut();
    let mut looks = world.query_filtered::<&mut Look, With<Player>>();
    looks.single_mut(world).expect("one player").pitch = pitch;
}

/// The player's eye pitch.
fn pitch(app: &mut App) -> f32 {
    let world = app.world_mut();
    let mut looks = world.query_filtered::<&Look, With<Player>>();
    looks.single(world).expect("one player").pitch
}

/// Runs `n` frames.
fn frames(app: &mut App, n: usize) {
    for _ in 0..n {
        app.update();
    }
}

/// A right click, pressed and released over two frames.
fn right_click(app: &mut App) {
    for state in [ButtonState::Pressed, ButtonState::Released] {
        app.world_mut().write_message(MouseButtonInput {
            button: MouseButton::Right,
            state,
            window: Entity::PLACEHOLDER,
        });
        app.update();
    }
}

/// How many items the bag holds in `slot`.
fn count(app: &App, slot: usize) -> u8 {
    app.world()
        .resource::<Inventory>()
        .stack(slot)
        .map_or(0, |stack| stack.count)
}

/// The knapping state.
fn state(app: &App) -> &Knapping {
    app.world().resource::<Knapping>()
}

/// The cells knocked off so far; zero when not striking.
fn removed(app: &App) -> u128 {
    match state(app) {
        Knapping::Striking(_, work) => work.removed,
        _ => 0,
    }
}

/// Enters knapping from the sky and picks recipe `n`, letting a frame pass after.
fn knap(app: &mut App, n: usize) {
    right_click(app);
    common::press(app, &format!("Knapping recipe {n}"));
    app.update();
}

/// Starts a blow at `cell` and lets `n` frames run.
fn strike(app: &mut App, cell: usize, n: usize) {
    app.world_mut().trigger(KnapCell::Click(cell));
    frames(app, n);
}

/// A right click at the sky with flint in both hands opens the recipe list.
#[test]
fn right_click_at_the_sky_opens_the_picker() {
    let mut app = scene();
    right_click(&mut app);
    assert!(common::named(&mut app, "Knapping recipe 0").is_some());
    assert!(matches!(state(&app), Knapping::Choosing(_)));
}

/// Aiming at a block, or holding flint in one hand only, does not start knapping.
#[test]
fn blocks_and_single_flint_do_not_knap() {
    let mut app = scene();
    look(&mut app, -1.5);
    right_click(&mut app);
    assert!(!state(&app).is_active());
    let mut app = scene();
    app.world_mut()
        .resource_mut::<Inventory>()
        .slots
        .take(Inventory::OFFHAND, voxel_player::TransferAmount::Stack);
    right_click(&mut app);
    assert!(!state(&app).is_active());
}

/// Picking a recipe holds the flake before the eyes, seen in first person.
#[test]
fn picking_a_recipe_starts_striking() {
    let mut app = scene();
    *app.world_mut().resource_mut::<PlayerView>() = PlayerView::Rear;
    knap(&mut app, 0);
    assert!(
        matches!(state(&app), Knapping::Striking(_, work) if work.recipe == 0)
    );
    assert_eq!(*app.world().resource::<PlayerView>(), PlayerView::First);
    assert!((pitch(&mut app) - KNAP_PITCH).abs() < 1e-6);
    assert!(common::named(&mut app, "Knapping progress").is_some());
}

/// The click that picks a recipe never strikes a cell as well.
#[test]
fn picking_does_not_strike() {
    let mut app = scene();
    right_click(&mut app);
    let recipe = common::named(&mut app, "Knapping recipe 0").unwrap();
    app.world_mut()
        .trigger(bevy::ui_widgets::Activate { entity: recipe });
    app.world_mut().trigger(KnapCell::Click(5));
    frames(&mut app, 20);
    assert_eq!(removed(&app), 0);
}

/// A cell comes off when the blow lands, not when it starts.
#[test]
fn strikes_land_at_the_hit() {
    let mut app = scene();
    knap(&mut app, 0);
    strike(&mut app, 5, 4);
    assert_eq!(removed(&app), 0, "still swinging");
    frames(&mut app, 8);
    assert_eq!(removed(&app), 1 << 5);
}

/// Sweeping strikes the first cell; cells swept while the hand is busy fall at once, and kept,
/// fallen or aimed-at cells are passed over.
#[test]
fn sweeping_drops_cells_while_the_hand_is_busy() {
    let mut app = scene();
    knap(&mut app, 0);
    for cell in [5, 6, 0, 5, 6] {
        app.world_mut().trigger(KnapCell::Sweep(cell));
    }
    assert!(
        matches!(*state(&app), Knapping::Striking(_, work) if matches!(work.blow, Some((_, voxel_player::Blow::Strike(5))))),
        "{:?}",
        state(&app)
    );
    assert_eq!(removed(&app), 1 << 6);
    frames(&mut app, 20);
    assert_eq!(removed(&app), (1 << 5) | (1 << 6));
}

/// Once no waste touches the kept shape along an edge, the flake is done and the result goes
/// to the bag; the loose waste goes with the flake, without a burst of chips per cell.
#[test]
fn cutting_the_shape_free_finishes() {
    let mut app = rendered_scene();
    #[derive(Resource, Default)]
    struct Flakes(u32);
    app.init_resource::<Flakes>().add_observer(
        |event: On<'_, '_, voxel_world::MiningDebris>,
         mut flakes: ResMut<'_, Flakes>| {
            if matches!(*event, voxel_world::MiningDebris::Chips { .. }) {
                flakes.0 += 1;
            }
        },
    );
    // Recipe 0 keeps only the corner cell 0, whose edges touch cells 1 and 10.
    knap(&mut app, 0);
    strike(&mut app, 1, 20);
    assert!(state(&app).is_active(), "10 still touches the corner");
    strike(&mut app, 10, 20);
    assert!(!state(&app).is_active());
    let blade = common::item(&app, "flint_knife_blade");
    let bag = app.world().resource::<Inventory>();
    assert!(
        (0..Inventory::STORAGE.end)
            .any(|slot| bag.stack(slot) == Some(ItemStack::new(blade, 1)))
    );
    assert_eq!(
        app.world().resource::<Flakes>().0,
        2,
        "only the blows shed chips"
    );
}

/// Cells the recipe keeps cannot be knocked off.
#[test]
fn keep_cells_do_not_break() {
    let mut app = scene();
    knap(&mut app, 0);
    strike(&mut app, 0, 20);
    assert_eq!(removed(&app), 0);
}

/// Knocking off the last cell gives the result, spends the off hand's flint, keeps the
/// hammer and gives the old view back.
#[test]
fn finishing_gives_the_result() {
    let mut app = scene();
    *app.world_mut().resource_mut::<PlayerView>() = PlayerView::Rear;
    knap(&mut app, 1);
    strike(&mut app, 99, 20);
    let blade = common::item(&app, "flint_knife_blade");
    let bag = app.world().resource::<Inventory>();
    assert!(
        (0..Inventory::STORAGE.end)
            .any(|slot| bag.stack(slot) == Some(ItemStack::new(blade, 1)))
    );
    assert_eq!((count(&app, 0), count(&app, Inventory::OFFHAND)), (2, 2));
    assert!(!state(&app).is_active());
    assert_eq!(*app.world().resource::<PlayerView>(), PlayerView::Rear);
    assert!((pitch(&mut app) - 1.2).abs() < 1e-6);
}

/// Stages the materials used by the ordinary voxel item renderer.
fn rendered_scene() -> App {
    let mut app = scene();
    app.init_asset::<Mesh>()
        .init_asset::<StandardMaterial>()
        .init_asset::<voxel_render::VoxelMaterial>()
        .init_resource::<voxel_render::VoxelMaterials>();
    app
}

/// The flake hangs in front of the eyes, wherever the player model's hands are, so every
/// cell can be seen and clicked whatever model the player wears.
#[test]
fn flake_hangs_in_front_of_the_eyes() {
    let mut app = rendered_scene();
    // A model's off hand, which the flake must not follow.
    app.world_mut()
        .spawn(voxel_player::HandGrip(voxel_player::Hand::Off));
    knap(&mut app, 0);
    let world = app.world_mut();
    let (parent, transform) = world
        .query_filtered::<(&ChildOf, &Transform), With<voxel_player::KnapCore>>(
        )
        .single(world)
        .expect("one flake");
    let (parent, transform) = (parent.parent(), *transform);
    let camera = world
        .query_filtered::<Entity, With<voxel_player::PlayerCamera>>()
        .single(world)
        .expect("one player camera");
    assert_eq!(parent, camera);
    assert_eq!(transform, voxel_player::KnapCore::VIEW);
}

/// The final removed cell still sheds fresh chips after finishing closed the session.
#[test]
fn finishing_hit_sheds_chips() {
    let mut app = rendered_scene();
    #[derive(Resource, Default)]
    struct Flakes(u32);
    app.init_resource::<Flakes>().add_observer(
        |event: On<'_, '_, voxel_world::MiningDebris>,
         mut flakes: ResMut<'_, Flakes>| {
            if matches!(*event, voxel_world::MiningDebris::Chips { .. }) {
                flakes.0 += 1;
            }
        },
    );
    knap(&mut app, 1);
    strike(&mut app, 99, 12);
    assert!(!state(&app).is_active());
    assert_eq!(app.world().resource::<Flakes>().0, 1);
}

/// The flake samples terrain light at the player, exactly as an ordinary held item does.
#[test]
fn flake_uses_the_players_voxel_light() {
    let mut app = rendered_scene();
    knap(&mut app, 0);
    let world = app.world_mut();
    let core = world
        .query_filtered::<Entity, With<voxel_player::KnapCore>>()
        .single(world)
        .unwrap();
    let player = world
        .query_filtered::<Entity, With<Player>>()
        .single(world)
        .unwrap();
    assert_eq!(
        world.get::<voxel_world::LightFrom>(core),
        Some(&voxel_world::LightFrom(player))
    );
    assert!(world.get::<bevy::mesh::MeshTag>(core).is_some());
    // The renderer picks the material family from this layer.
    assert!(world.get::<voxel_render::ItemSurface>(core).is_some());
    // Each vertex opts into the same per-instance light channel as a held item.
    let mesh = world
        .resource::<Assets<Mesh>>()
        .get(&world.get::<Mesh3d>(core).unwrap().0)
        .unwrap();
    let Some(bevy::mesh::VertexAttributeValues::Float32x2(samples)) =
        mesh.attribute(Mesh::ATTRIBUTE_UV_1)
    else {
        panic!("the voxel shader requires texture and light coordinates");
    };
    assert_eq!(samples.len(), mesh.count_vertices());
    assert!(samples.iter().all(|&[_, light]| light == 0.));
}

/// With no room in the bag the result drops at the player's feet.
#[test]
fn full_bag_drops_the_result() {
    let mut app = scene();
    let log = common::item(&app, "log");
    let mut bag = app.world_mut().resource_mut::<Inventory>();
    for slot in 1..Inventory::STORAGE.end {
        bag.slots
            .insert_within(slot..slot + 1, ItemStack::new(log, 64));
    }
    knap(&mut app, 1);
    strike(&mut app, 99, 20);
    let blade = common::item(&app, "flint_knife_blade");
    let world = app.world_mut();
    assert!(
        world
            .query::<&voxel_world::DroppedItem>()
            .iter(world)
            .any(|drop| drop.stack().item == blade)
    );
    assert_eq!(count(&app, Inventory::OFFHAND), 2);
}

/// Cancelling before any strike costs nothing.
#[test]
fn escape_before_any_strike_costs_nothing() {
    let mut app = scene();
    knap(&mut app, 0);
    common::tap(&mut app, KeyCode::Escape);
    assert_eq!(count(&app, Inventory::OFFHAND), 3);
    assert!(!state(&app).is_active());
}

/// Cancelling after a cell came off spends the flake and gives the old view back.
#[test]
fn escape_after_a_strike_costs_one() {
    let mut app = scene();
    knap(&mut app, 0);
    strike(&mut app, 5, 20);
    common::tap(&mut app, KeyCode::Escape);
    assert_eq!(count(&app, Inventory::OFFHAND), 2);
    assert!(!state(&app).is_active());
    assert!((pitch(&mut app) - 1.2).abs() < 1e-6);
}

/// Escape on the frame a first blow would land cancels before it lands, so nothing is spent.
#[test]
fn escape_on_the_hit_frame_costs_once() {
    let mut app = scene();
    knap(&mut app, 0);
    // The blow lands on its ninth frame at 1/64 s; Escape arrives on that frame.
    app.world_mut().trigger(KnapCell::Click(5));
    frames(&mut app, 8);
    common::key(&mut app, KeyCode::Escape, ButtonState::Pressed);
    app.update();
    assert_eq!(count(&app, Inventory::OFFHAND), 3);
    assert!(!state(&app).is_active());
}

/// Losing the flint in hand cancels, and never spends what took its place.
#[test]
fn changed_hands_cancel_without_taking_other_items() {
    let mut app = scene();
    knap(&mut app, 0);
    strike(&mut app, 5, 20);
    let rock = common::item(&app, "rock");
    let mut bag = app.world_mut().resource_mut::<Inventory>();
    bag.slots
        .take(Inventory::OFFHAND, voxel_player::TransferAmount::Stack);
    bag.slots.insert_within(
        Inventory::OFFHAND..Inventory::SLOTS,
        ItemStack::new(rock, 5),
    );
    frames(&mut app, 2);
    assert!(!state(&app).is_active());
    assert_eq!(count(&app, Inventory::OFFHAND), 5);
}

/// E and the number keys neither open the bag nor change the selection while knapping.
#[test]
fn keys_do_nothing_while_knapping() {
    let mut app = scene();
    knap(&mut app, 0);
    common::tap(&mut app, KeyCode::KeyE);
    common::tap(&mut app, KeyCode::Digit3);
    assert!(state(&app).is_active());
    assert!(common::named(&mut app, "Knapping progress").is_some());
    assert_eq!(
        app.world()
            .resource::<voxel_player::HotbarSelection>()
            .index(),
        0
    );
}

/// Reloading abandons the flake at the cost of a cancellation, without charging live play.
#[test]
fn saving_while_knapping_restores_the_view_and_settles_the_flake_once() {
    let dir = std::env::temp_dir()
        .join(format!("voxel-player-knap-save-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut app =
        common::player_app_unstarted(true, common::registry(), |_| {});
    let registry = Arc::clone(&app.world().resource::<Blocks>().0);
    let level = Level::builder().name("knap".into()).seed(3).build();
    let save =
        WorldSave::create(dir.clone(), &level, registry).expect("world opens");
    app.insert_resource(save);
    app.update();
    let mut app = stage(app);
    *app.world_mut().resource_mut::<PlayerView>() = PlayerView::Rear;
    knap(&mut app, 0);
    let reopened = |app: &mut App, wait| {
        app.world_mut().trigger(SaveWorld { wait });
        let mut resumed =
            common::player_app_unstarted(true, common::registry(), |_| {});
        let registry = Arc::clone(&resumed.world().resource::<Blocks>().0);
        resumed
            .insert_resource(WorldSave::open(dir.clone(), registry).unwrap());
        resumed.update();
        resumed
    };
    let untouched = reopened(&mut app, false);
    assert_eq!(count(&untouched, Inventory::OFFHAND), 3);
    strike(&mut app, 5, 20);
    for wait in [false, true] {
        let mut resumed = reopened(&mut app, wait);
        assert!(!state(&resumed).is_active());
        assert_eq!(*resumed.world().resource::<PlayerView>(), PlayerView::Rear);
        assert!((pitch(&mut resumed) - 1.2).abs() < 1e-6);
        assert_eq!(count(&resumed, Inventory::OFFHAND), 2);
        assert_eq!(count(&app, Inventory::OFFHAND), 3);
    }
    common::tap(&mut app, KeyCode::Escape);
    assert_eq!(count(&reopened(&mut app, true), Inventory::OFFHAND), 2);

    // Saving before completion also leaves exactly one payment and one output.
    knap(&mut app, 1);
    assert_eq!(count(&reopened(&mut app, false), Inventory::OFFHAND), 2);
    strike(&mut app, 99, 20);
    let completed = reopened(&mut app, true);
    assert_eq!(count(&completed, Inventory::OFFHAND), 1);
    assert_eq!(
        completed.world().resource::<Inventory>().stack(1),
        Some(ItemStack::new(
            common::item(&completed, "flint_knife_blade"),
            1
        ))
    );
    std::fs::remove_dir_all(&dir).expect("cleanup");
}

/// Whether the knapping hint shows.
fn hint_shown(app: &mut App) -> bool {
    let hint = common::named(app, "Knapping hint").expect("the hint exists");
    app.world().get::<Visibility>(hint) != Some(&Visibility::Hidden)
}

/// Spectators cannot start a session even when both hands hold flint.
#[test]
fn spectator_does_not_offer_knapping() {
    let mut app = scene();
    assert!(hint_shown(&mut app));
    common::tap(&mut app, KeyCode::F4);
    assert!(!hint_shown(&mut app));
}

/// A same-frame move or leave updates the hover without redirecting or dropping the press;
/// moving on with the button held sweeps, and a released button sweeps nothing.
#[test]
fn a_blow_uses_the_cell_under_the_press() {
    use bevy::camera::{CameraProjection, RenderTargetInfo};
    use bevy::window::{CursorLeft, CursorMoved, PrimaryWindow, WindowEvent};
    use voxel_player::{Blow, KnapCore, KnapHover, PlayerCamera};

    for leave in [false, true] {
        let mut app = rendered_scene();
        knap(&mut app, 0);
        let world = app.world_mut();
        let window = world.spawn((Window::default(), PrimaryWindow)).id();
        let core_entity = world
            .query_filtered::<Entity, With<KnapCore>>()
            .single(world)
            .unwrap();
        let (mut camera, eye) = world.query_filtered::<(&mut Camera, &GlobalTransform), With<PlayerCamera>>().single_mut(world).unwrap();
        // Supply the viewport a renderer would publish, with the flake facing the eyes.
        camera.computed.target_info = Some(RenderTargetInfo {
            physical_size: UVec2::splat(600),
            scale_factor: 1.,
        });
        camera.computed.clip_from_view =
            PerspectiveProjection::default().get_clip_from_view();
        let core = eye.mul_transform(Transform::from_xyz(0., 0., -0.4));
        let moved = |cell| {
            WindowEvent::CursorMoved(CursorMoved {
                window,
                position: camera
                    .world_to_viewport(
                        eye,
                        core.transform_point(KnapCore::cell_centre(cell)),
                    )
                    .unwrap(),
                delta: None,
            })
        };
        let start = moved(5);
        let end = if leave {
            WindowEvent::CursorLeft(CursorLeft { window })
        } else {
            moved(6)
        };
        let after = moved(7);
        world.entity_mut(core_entity).insert(core);
        let press = MouseButtonInput {
            window,
            button: MouseButton::Left,
            state: ButtonState::Pressed,
        };
        world.write_message(start);
        world.write_message(WindowEvent::MouseButtonInput(press));
        world.write_message(press);
        world.write_message(end);
        app.update();
        assert_eq!(
            app.world().resource::<KnapHover>().0,
            (!leave).then_some(6)
        );
        assert!(
            matches!(*state(&app), Knapping::Striking(_, work) if matches!(work.blow, Some((_, Blow::Strike(5))))),
            "{:?}",
            state(&app)
        );
        assert_eq!(
            removed(&app),
            if leave { 0 } else { 1 << 6 },
            "sweeping 6 while 5 is struck drops it at once"
        );
        let release = MouseButtonInput {
            state: ButtonState::Released,
            ..press
        };
        app.world_mut()
            .write_message(WindowEvent::MouseButtonInput(release));
        app.world_mut().write_message(after);
        app.update();
        assert_eq!(removed(&app) & 1 << 7, 0, "released, nothing is swept");
    }
}

/// Two flints and the open sky show the hint; ground, one flint or knapping hide it.
#[test]
fn hint_shows_with_two_flints_at_the_sky() {
    let mut app = scene();
    assert!(hint_shown(&mut app));
    look(&mut app, -1.5);
    frames(&mut app, 2);
    assert!(!hint_shown(&mut app), "aiming at the ground");
    look(&mut app, 1.2);
    frames(&mut app, 2);
    assert!(hint_shown(&mut app));
    knap(&mut app, 0);
    assert!(!hint_shown(&mut app), "knapping");
    common::tap(&mut app, KeyCode::Escape);
    app.world_mut()
        .resource_mut::<Inventory>()
        .slots
        .take(Inventory::OFFHAND, voxel_player::TransferAmount::Stack);
    frames(&mut app, 2);
    assert!(!hint_shown(&mut app), "one flint");
}

/// The progress line names the result and counts the cells still holding the shape.
#[test]
fn progress_counts_down() {
    let mut app = scene();
    knap(&mut app, 0);
    // Recipe 0 keeps cell 0, held by cells 1 and 10; a far cell does not count.
    strike(&mut app, 5, 20);
    let line = common::named(&mut app, "Knapping progress").unwrap();
    let text = app.world().get::<Children>(line).unwrap()[0];
    assert!(app.world().get::<Text>(text).unwrap().0.contains("2 left"));
    strike(&mut app, 1, 20);
    assert!(app.world().get::<Text>(text).unwrap().0.contains("1 left"));
    // Changing locale while the flake stays still must also refresh its cached progress.
    app.world_mut()
        .resource_mut::<voxel_player::GameSettings>()
        .language = "zh_cn".into();
    app.update();
    let localized = &app.world().get::<Text>(text).unwrap().0;
    assert!(localized.contains("还剩 1 格"), "{localized}");
    assert!(localized.contains("Esc 取消"), "{localized}");
}
