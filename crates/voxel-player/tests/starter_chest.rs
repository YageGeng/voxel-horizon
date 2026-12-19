//! Starter chest placement through the normal player and world-edit systems.
mod common;

use std::sync::Arc;

use bevy::{
    ecs::system::RunSystemOnce,
    input::{ButtonState, mouse::MouseButtonInput},
    prelude::*,
};
use voxel_block::BlockId;
use voxel_chunk::ChunkPos;
use voxel_player::{InventorySlot, Look, Player, Target};
use voxel_world::{ChunkData, ChunkMap, Generator, ReadVoxels, VoxelWorld};

/// Installs the actual seeded terrain for a candidate and all its vertical neighbors.
fn load_terrain(app: &mut App, cell: IVec3) {
    for height in [cell.y - 1, cell.y, cell.y + 1] {
        let pos = ChunkPos::from_world(cell.with_y(height)).0;
        if app.world().resource::<ChunkMap>().0.contains_key(&pos) {
            continue;
        }
        let chunk = app.world().resource::<Generator>().generate(pos);
        let entity = app.world_mut().spawn(ChunkData(Arc::new(chunk))).id();
        app.world_mut()
            .resource_mut::<ChunkMap>()
            .0
            .insert(pos, entity);
    }
}

/// Starter placement waits for terrain and player clearance, then runs exactly once.
#[test]
fn starter_chest_waits_for_clearance_and_is_not_replaced_after_breaking() {
    let mut app = common::player_app_with_registry(
        false,
        common::registry_with_chest("chest"),
    );
    // Reproduce the game schedule: player edits precede streaming and its chunk-collection phase.
    app.configure_sets(
        Update,
        (
            voxel_player::PlayerSet::Interact,
            voxel_world::StreamingSet::Plan,
            voxel_world::StreamingSet::Dispatch,
            voxel_world::StreamingSet::Collect,
        )
            .chain(),
    );
    let spawn = common::feet(&mut app);
    let cell = IVec3::new(0, 55, -3);
    load_terrain(&mut app, cell);
    common::place_player(&mut app, cell.as_vec3() + Vec3::new(0.5, 0., 0.5));
    app.update();
    let block = move |world: VoxelWorld<'_, '_>| world.block(cell);
    assert_eq!(
        app.world_mut().run_system_once(block).unwrap(),
        Some(BlockId::AIR)
    );
    common::place_player(&mut app, spawn);
    app.update();
    load_terrain(&mut app, spawn.floor().as_ivec3());
    // Approach the chest along its near side so tall plants on the slope do not intercept the click.
    let near_z = cell.z + 1;
    let ground = app
        .world()
        .resource::<Generator>()
        .0
        .surface_height(cell.x, near_z);
    let feet = Vec3::new(
        cell.x as f32 + 0.5,
        (ground + 1) as f32,
        near_z as f32 + 0.5,
    );
    common::place_player(&mut app, feet);
    let chest_centre = cell.as_vec3() + Vec3::splat(0.5);
    let eye = feet + Player::EYE_HEIGHT * Vec3::Y;
    let world = app.world_mut();
    world
        .query_filtered::<&mut Look, With<Player>>()
        .single_mut(world)
        .unwrap()
        .pitch = (chest_centre.y - eye.y).atan2(eye.z - chest_centre.z);
    app.update();
    app.update();
    assert_eq!(
        app.world().resource::<Target>().0.map(|hit| hit.cell),
        Some(cell)
    );
    app.world_mut().write_message(MouseButtonInput {
        button: MouseButton::Right,
        state: ButtonState::Pressed,
        window: Entity::PLACEHOLDER,
    });
    app.update();
    let world = app.world_mut();
    assert_eq!(
        world
            .query::<&InventorySlot>()
            .iter(world)
            .filter_map(InventorySlot::block_index)
            .count(),
        voxel_world::CHEST_SLOTS
    );
    let facing = app
        .world_mut()
        .run_system_once(move |world: VoxelWorld<'_, '_>| {
            world
                .registry()
                .property(world.block(cell).unwrap(), "facing")
                .map(str::to_owned)
        })
        .unwrap();
    assert_eq!(facing.as_deref(), Some("south"));
    app.world_mut()
        .run_system_once(move |mut world: VoxelWorld<'_, '_>| {
            world.set_block(cell, BlockId::AIR)
        })
        .unwrap()
        .unwrap();
    app.update();
    assert_eq!(
        app.world_mut().run_system_once(block).unwrap(),
        Some(BlockId::AIR)
    );
}

/// A meadow plant at the preferred site does not displace the starter chest, but water is preserved.
#[test]
fn starter_chest_replaces_ground_cover_without_draining_water() {
    for (name, should_replace) in common::GROUND_COVER
        .map(|plant| (plant, true))
        .into_iter()
        .chain([("water", false)])
    {
        let mut app = common::player_app_with_registry(
            false,
            common::registry_with_chest("chest"),
        );
        let feet = common::feet(&mut app).floor().as_ivec3();
        let z = feet.z - 3;
        let y = app
            .world()
            .resource::<Generator>()
            .0
            .surface_height(feet.x, z);
        let cell = IVec3::new(feet.x, y + 1, z);
        load_terrain(&mut app, cell);
        let before = common::id(&app, name);
        app.world_mut()
            .run_system_once(move |mut world: VoxelWorld<'_, '_>| {
                world.set_block(cell, before).unwrap();
            })
            .unwrap();
        app.update();
        let after = app
            .world_mut()
            .run_system_once(move |world: VoxelWorld<'_, '_>| {
                world.block(cell).unwrap()
            })
            .unwrap();
        if should_replace {
            assert!(
                app.world()
                    .resource::<voxel_assets::Blocks>()
                    .0
                    .is_chest(after),
                "{name} remained at {cell:?}"
            );
        } else {
            assert_eq!(after, before);
        }
    }
}

/// Custom storage blocks are available without opting a pack into the starter chest.
#[test]
fn pack_without_the_named_starter_chest_keeps_its_original_terrain() {
    let mut app = common::player_app(false);
    let cell = IVec3::new(0, 55, -3);
    load_terrain(&mut app, cell);
    app.update();
    let block = app
        .world_mut()
        .run_system_once(move |world: VoxelWorld<'_, '_>| world.block(cell))
        .unwrap();
    assert_eq!(block, Some(BlockId::AIR));
}

/// A wet regional shoreline at the origin moves player, camera and oriented chest together, in either load order.
#[test]
fn flooded_origin_relocates_spawn_and_chest_independently_of_stream_order() {
    for reversed in [false, true] {
        let mut app = common::player_app_with_settings(
            false,
            common::registry_with_chest("chest"),
            |config| {
                // TERRAIN_REVISION 14: the first dry site is one block east of this flooded
                // origin, and the first chest candidate north of it is dry.
                config.seed = 13;
                // Keep the shoreline within the reduced lowland detail amplitude.
                config.height_spline = vec![[-1., -0.06], [1., -0.06]];
                config.detail_frequency = 0.1;
            },
        );
        let generator = Arc::clone(&app.world().resource::<Generator>().0);
        assert_eq!(
            generator.water_at(0, 0),
            Some((voxel_world::WaterBody::Ocean, 48))
        );
        let (origin, local) = ChunkPos::from_world(IVec3::new(0, 48, 0));
        assert_eq!(
            generator.generate(origin).get(local),
            common::id(&app, "water")
        );
        let feet = common::feet(&mut app);
        let site = feet.floor().as_ivec3();
        assert_eq!(site, IVec3::new(1, 49, 0));
        assert!(generator.water_at(site.x, site.z).is_none());
        let eye = app.world_mut().query_filtered::<&GlobalTransform, With<voxel_world::StreamingAnchor>>()
            .single(app.world()).unwrap().translation();
        assert_eq!(eye, feet + voxel_player::Player::EYE_HEIGHT * Vec3::Y);

        // Stream each candidate independently to exercise waiting on unknown higher-priority cells.
        let mut sites = [
            (0, -3),
            (2, -2),
            (-2, -2),
            (3, 0),
            (-3, 0),
            (2, 2),
            (-2, 2),
            (0, 3),
        ]
        .map(|(dx, dz)| {
            let (x, z) = (site.x + dx, site.z + dz);
            IVec3::new(x, generator.surface_height(x, z) + 1, z)
        });
        if reversed {
            sites.reverse();
        }
        load_terrain(&mut app, site);
        for cell in sites {
            load_terrain(&mut app, cell);
            app.update();
        }
        let chest = app
            .world_mut()
            .run_system_once(move |mut world: VoxelWorld<'_, '_>| {
                let ground = world.block(site - IVec3::Y).unwrap();
                assert!(world.registry().state(ground).solid);
                assert_eq!(world.block(site), Some(BlockId::AIR));
                assert_eq!(world.block(site + IVec3::Y), Some(BlockId::AIR));
                let chests: Vec<_> = sites
                    .into_iter()
                    .filter(|&cell| world.open_chest(cell).is_some())
                    .collect();
                assert_eq!(chests.len(), 1);
                let cell = chests[0];
                let id = world.block(cell).unwrap();
                assert_eq!(
                    world.registry().property(id, "facing"),
                    Some("south")
                );
                cell
            })
            .unwrap();
        assert_eq!(chest, sites[if reversed { 7 } else { 0 }]);
    }
}

/// Every candidate in the bounded ocean fixture is wet, so the player starts above the sea.
#[test]
fn all_water_search_falls_back_above_the_origin() {
    // Extreme water settings clamp to the natural terrain ceiling; the layers above it
    // are reserved for player construction.
    let top = voxel_worldgen::NATURAL_TOP - 1;
    for (configured, surface) in [(48, 48), (i32::MAX, top)] {
        let mut app = common::player_app_with_settings(
            false,
            common::registry_with_chest("chest"),
            |config| {
                // Negative elevation is relative to the configured sea.
                config.height_spline = vec![[-1., -8.], [1., -8.]];
                config.seed = 166;
                config.sea_level = Some(configured);
            },
        );
        let generator = Arc::clone(&app.world().resource::<Generator>().0);
        for x in -64_i32..=64 {
            for z in -(64 - x.abs())..=(64 - x.abs()) {
                assert_eq!(
                    generator.water_at(x, z),
                    Some((voxel_world::WaterBody::Ocean, surface))
                );
            }
        }
        assert_eq!(
            common::feet(&mut app),
            Vec3::new(0.5, (surface + 1) as f32, 0.5)
        );
        assert_eq!(generator.erosion_cache_stats().builds, 4);
    }
}

/// A northeast site has different dominant directions from this spawn and from the world origin.
#[test]
fn relocated_chest_faces_the_spawn_on_an_edited_site() {
    let mut app = common::player_app_with_settings(
        false,
        common::registry_with_chest("chest"),
        |config| {
            // TERRAIN_REVISION 14: the first dry site is one block east of this flooded
            // origin, and the first chest candidate north of it is dry.
            config.seed = 13;
            // Keep the shoreline within the reduced lowland detail amplitude.
            config.height_spline = vec![[-1., -0.06], [1., -0.06]];
            config.detail_frequency = 0.1;
        },
    );
    let g = Arc::clone(&app.world().resource::<Generator>().0);
    let north = IVec3::new(1, g.surface_height(1, -3) + 1, -3);
    let northeast = IVec3::new(3, g.surface_height(3, -2) + 1, -2);
    load_terrain(&mut app, north);
    load_terrain(&mut app, northeast);
    let stone = common::id(&app, "stone");
    app.world_mut()
        .run_system_once(move |mut world: VoxelWorld<'_, '_>| {
            // Keep the first site occupied and supply two clear cells on the second site's edited floor.
            for (cell, id) in [
                (north, stone),
                (northeast - IVec3::Y, stone),
                (northeast, BlockId::AIR),
                (northeast + IVec3::Y, BlockId::AIR),
            ] {
                world.set_block(cell, id).unwrap();
            }
        })
        .unwrap();
    app.update();
    let facing = app
        .world_mut()
        .run_system_once(move |world: VoxelWorld<'_, '_>| {
            world
                .registry()
                .property(world.block(northeast).unwrap(), "facing")
                .map(str::to_owned)
        })
        .unwrap();
    assert_eq!(facing.as_deref(), Some("south"));
}
