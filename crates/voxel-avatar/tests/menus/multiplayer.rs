//! Headless coverage of avatar ownership across the model screen, roulette and rendering.

use std::fs;

use bevy::input::{ButtonState, mouse::MouseButtonInput};
use bevy::mesh::skinning::SkinnedMesh;
use bevy::picking::pointer::PointerButton;
use bevy::prelude::*;
use voxel_avatar::{AvatarAppearance, AvatarRoot, ExtraLock, HeldModel};
use voxel_player::{HandSwing, Inventory, Item, OnGround, Player, PlayerView};
use voxel_render::{VoxelMaterial, VoxelMaterials};
use voxel_scene::LightFrom;
use voxel_ui::GameSettings;

use super::common::{
    FEET, avatar_app, avatar_models, capture, click_named, copy_dir,
    local_player, named, place_player, press, settle, tap,
};

/// Spawns a remote before the first update so its rig can attach before the local one.
fn remote(app: &mut App, model: &str, texture: &str) -> Entity {
    app.world_mut()
        .spawn((
            Player,
            AvatarAppearance {
                model: model.to_owned(),
                texture: texture.to_owned(),
            },
            OnGround(true),
            Transform::default(),
            Visibility::Inherited,
        ))
        .id()
}

/// Finds the worn body attached directly to the given player.
fn body(app: &mut App, player: Entity) -> Entity {
    let world = app.world_mut();
    world
        .query_filtered::<(Entity, &ChildOf), With<AvatarRoot>>()
        .iter(world)
        .find(|(_, parent)| parent.parent() == player)
        .map(|(entity, _)| entity)
        .expect("the player wears an avatar")
}

/// Reads the material handle from a skinned mesh.
fn skin(world: &World, mesh: Entity) -> Handle<StandardMaterial> {
    Handle::clone(
        &world
            .get::<MeshMaterial3d<StandardMaterial>>(mesh)
            .expect("skinned mesh has a material")
            .0,
    )
}

/// Reads the image used by the given skin material.
fn image(world: &World, skin: &Handle<StandardMaterial>) -> Handle<Image> {
    Handle::clone(
        world
            .resource::<Assets<StandardMaterial>>()
            .get(skin)
            .expect("skin material is loaded")
            .base_color_texture
            .as_ref()
            .expect("skin material has an image"),
    )
}

/// Switching the local skin updates both local meshes and reuses the remote's blue material.
#[test]
fn texture_selection_only_changes_local_mesh_handles() {
    let mut app = avatar_app(&avatar_models("multiplayer-texture"));
    let remote = remote(&mut app, "default", "blue");
    let window = capture(&mut app);
    settle(&mut app);
    let local = local_player(app.world());
    let local_body = body(&mut app, local);
    let remote_body = body(&mut app, remote);
    let world = app.world_mut();
    let arms = world
        .query_filtered::<Entity, (With<SkinnedMesh>, Without<AvatarRoot>)>()
        .single(world)
        .expect("only the local player has first-person arms");
    let default_skin = skin(world, local_body);
    let remote_skin = skin(world, remote_body);
    let default_image = image(world, &default_skin);
    let remote_image = image(world, &remote_skin);
    assert_ne!(default_skin, remote_skin);
    assert_ne!(default_image, remote_image);
    assert_eq!(skin(world, arms), default_skin);

    tap(&mut app, KeyCode::KeyY);
    click_named(&mut app, window, "Avatar texture", PointerButton::Primary);
    let world = app.world();
    assert_eq!(skin(world, local_body), remote_skin);
    assert_eq!(skin(world, arms), remote_skin);
    assert_eq!(skin(world, remote_body), remote_skin);
    assert_eq!(image(world, &remote_skin), remote_image);
    assert_eq!(image(world, &default_skin), default_image);
    for player in [local, remote] {
        assert_eq!(
            world.get::<AvatarAppearance>(player).unwrap().texture,
            "blue"
        );
    }
    click_named(&mut app, window, "Avatar texture", PointerButton::Secondary);
    let world = app.world();
    assert_eq!(skin(world, local_body), default_skin);
    assert_eq!(skin(world, remote_body), remote_skin);
    assert_eq!(
        world
            .get::<AvatarRoot>(remote_body)
            .unwrap()
            .animator()
            .texture(),
        "blue"
    );
}

/// Scene updates replace only the owner who requested a different rig, in either direction.
#[test]
fn model_swaps_preserve_the_other_players_root() {
    let dir = avatar_models("multiplayer-model");
    copy_dir(&dir.join("copy"), &dir.join("remote-model"));
    let mut app = avatar_app(&dir);
    let remote = remote(&mut app, "default", "");
    capture(&mut app);
    settle(&mut app);
    let local = local_player(app.world());
    let initial_local = body(&mut app, local);
    let initial_remote = body(&mut app, remote);

    tap(&mut app, KeyCode::KeyY);
    press(&mut app, "Avatar entry copy");
    settle(&mut app);
    let copy = body(&mut app, local);
    assert_ne!(copy, initial_local);
    let world = app.world();
    assert!(world.get_entity(initial_local).is_err());
    assert_eq!(
        world.get::<AvatarRoot>(copy).unwrap().pack().metadata.name,
        "Copy"
    );
    assert_eq!(
        world
            .get::<AvatarRoot>(initial_remote)
            .unwrap()
            .pack()
            .metadata
            .name,
        "Default"
    );
    assert_eq!(
        world.get::<AvatarAppearance>(remote).unwrap().model,
        "default"
    );

    // A remote model change must neither rebuild the local body nor close its roulette.
    tap(&mut app, KeyCode::Escape);
    tap(&mut app, KeyCode::KeyZ);
    assert!(named(&mut app, "Roulette").is_some());
    app.world_mut().entity_mut(remote).insert(AvatarAppearance {
        model: "unavailable".into(),
        texture: "blue".into(),
    });
    app.update();
    assert_eq!(body(&mut app, remote), initial_remote);
    assert_eq!(
        app.world()
            .get::<AvatarRoot>(initial_remote)
            .unwrap()
            .animator()
            .texture(),
        "blue"
    );
    app.world_mut()
        .get_mut::<AvatarAppearance>(remote)
        .unwrap()
        .model = "remote-model".into();
    settle(&mut app);
    let remote_copy = body(&mut app, remote);
    assert_ne!(remote_copy, initial_remote);
    assert_eq!(body(&mut app, local), copy);
    assert!(named(&mut app, "Roulette").is_some());
    let world = app.world();
    let remote_rig = world.get::<AvatarRoot>(remote_copy).unwrap().pack();
    let local_rig = world.get::<AvatarRoot>(copy).unwrap().pack();
    assert_eq!(remote_rig.metadata.name, "Copy");
    assert!(!std::sync::Arc::ptr_eq(remote_rig, local_rig));
}

/// The local camera and controls affect only its body, hand swing, extra animation and lock.
#[test]
fn first_person_and_roulette_are_local_to_the_player() {
    let dir = avatar_models("multiplayer-animation");
    let scripts = dir.join("copy/functions");
    fs::create_dir(&scripts).unwrap();
    fs::write(
        scripts.join("swing@player_update.molang"),
        "v.test_swing = ysm.swinging; v.test_first = q.is_first_person; v.copy_config = v.roaming.red_bow_headdress;",
    )
    .unwrap();
    let mut app = avatar_app(&dir);
    app.world_mut().resource_mut::<GameSettings>().avatar.model = "copy".into();
    let remote = remote(&mut app, "copy", "");
    let window = capture(&mut app);
    settle(&mut app);
    place_player(&mut app, Vec3::new(0.5, FEET, 0.5));
    app.insert_resource(PlayerView::First);
    app.update();
    let local = local_player(app.world());
    let local_body = body(&mut app, local);
    let remote_body = body(&mut app, remote);
    let world = app.world();
    assert_eq!(
        world.get::<Visibility>(local_body),
        Some(&Visibility::Hidden)
    );
    assert_eq!(
        world.get::<Visibility>(remote_body),
        Some(&Visibility::Inherited)
    );

    app.world_mut().write_message(MouseButtonInput {
        button: MouseButton::Left,
        state: ButtonState::Pressed,
        window,
    });
    app.update();
    let world = app.world();
    let active = |player| {
        world
            .get::<HandSwing>(player)
            .unwrap()
            .phase(world.resource::<Time<Virtual>>().elapsed())
            .is_some()
    };
    assert!(active(local));
    assert!(!active(remote));
    for (body, expected) in [(local_body, 1.), (remote_body, 0.)] {
        let animator = world.get::<AvatarRoot>(body).unwrap().animator();
        assert_eq!(animator.variable("v.test_swing"), Some(expected));
        assert_eq!(animator.variable("v.test_first"), Some(expected));
    }
    app.world_mut().write_message(MouseButtonInput {
        button: MouseButton::Left,
        state: ButtonState::Released,
        window,
    });
    app.update();

    tap(&mut app, KeyCode::KeyZ);
    press(&mut app, "Roulette lock");
    press(&mut app, "Roulette slot 1");
    let world = app.world();
    assert_eq!(world.get::<ExtraLock>(local), Some(&ExtraLock(true)));
    assert_eq!(world.get::<ExtraLock>(remote), Some(&ExtraLock(false)));
    for (body, extra) in [(local_body, Some("extra1")), (remote_body, None)] {
        assert_eq!(
            world
                .get::<AvatarRoot>(body)
                .unwrap()
                .animator()
                .extra_playing(),
            extra
        );
    }

    // Going airborne interrupts only the player whose own lock is off.
    assert!(
        app.world_mut()
            .get_mut::<AvatarRoot>(remote_body)
            .unwrap()
            .animator_mut()
            .play_extra("extra1")
    );
    place_player(&mut app, Vec3::new(0.5, FEET + 4., 0.5));
    // Observe the airborne animation after a complete movement step.
    app.insert_resource(bevy::time::TimeUpdateStrategy::ManualDuration(
        voxel_core::DayTime::TICK,
    ));
    app.update();
    let world = app.world();
    assert!(!world.get::<OnGround>(remote).unwrap().0);
    assert_eq!(
        world
            .get::<AvatarRoot>(local_body)
            .unwrap()
            .animator()
            .extra_playing(),
        Some("extra1")
    );
    assert_eq!(
        world
            .get::<AvatarRoot>(remote_body)
            .unwrap()
            .animator()
            .extra_playing(),
        None
    );

    // Replicated values must be applied to the remote rig before animation samples them.
    let received = app.world().resource::<Time<Real>>().elapsed();
    app.world_mut().entity_mut(remote).insert((
        ExtraLock(true),
        voxel_avatar::AvatarConfigValues(
            "copy".into(),
            vec![("v.roaming.red_bow_headdress".into(), 2.)],
        ),
        voxel_avatar::RemoteAvatarClip {
            name: Some("extra1".into()),
            received,
            age: std::time::Duration::from_millis(50),
        },
    ));
    app.update();
    assert_eq!(
        app.world()
            .get::<AvatarRoot>(remote_body)
            .unwrap()
            .animator()
            .variable("v.copy_config"),
        Some(2.)
    );
    assert_eq!(
        app.world()
            .get::<AvatarRoot>(remote_body)
            .unwrap()
            .animator()
            .extra_playing(),
        Some("extra1")
    );
}

/// Local inventory changes update both local grips while the remote item stays equipped.
#[test]
fn held_items_follow_their_own_player() {
    let mut app = avatar_app(&avatar_models("multiplayer-held"));
    app.init_asset::<VoxelMaterial>()
        .init_resource::<VoxelMaterials>();
    let remote = remote(&mut app, "default", "");
    settle(&mut app);
    let local = local_player(app.world());
    let pick = super::common::item(&app, "stone_pickaxe");
    let stone = super::common::item(&app, "stone");
    assert!(
        app.world_mut()
            .get_mut::<Inventory>(local)
            .unwrap()
            .collect_one(pick)
    );
    assert!(
        app.world_mut()
            .get_mut::<Inventory>(remote)
            .unwrap()
            .collect_one(stone)
    );
    app.update();

    let world = app.world_mut();
    let mut items = world.query::<(&HeldModel, &LightFrom)>();
    let held = |world: &World,
                items: &mut QueryState<(&HeldModel, &LightFrom)>,
                owner|
     -> Vec<Item> {
        items
            .iter(world)
            .filter(|(_, light)| light.0 == owner)
            .map(|(item, _)| item.0)
            .collect()
    };
    assert_eq!(held(world, &mut items, local), [pick, pick]);
    assert_eq!(held(world, &mut items, remote), [stone]);
    world.get_mut::<Inventory>(local).unwrap().slots.take_one(0);
    app.update();
    assert!(held(app.world(), &mut items, local).is_empty());
    assert_eq!(held(app.world(), &mut items, remote), [stone]);
}
