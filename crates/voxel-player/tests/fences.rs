//! Exercises the shipped fence content through player input and real chunk streaming.

use std::time::{Duration, Instant};
use voxel_player::Item;

use bevy::asset::AssetPlugin;
use bevy::ecs::system::RunSystemOnce;
use bevy::image::{CompressedImageFormats, ImageLoader, ImagePlugin};
use bevy::input::{
    ButtonState, InputPlugin,
    keyboard::{Key, KeyboardInput, NativeKey},
    mouse::MouseButtonInput,
};
use bevy::prelude::*;
use bevy::render::storage::ShaderBuffer;
use bevy::state::app::StatesPlugin;
use bevy::time::TimeUpdateStrategy;
use voxel_assets::{Blocks, VoxelAssetsPlugin};
use voxel_block::{Aabb, BlockId};
use voxel_chunk::ChunkPos;
use voxel_physics::VoxelCollider;
use voxel_player::{
    Look, OnGround, PhysicsPos, Player, Target, VoxelPlayerPlugin,
};
use voxel_render::{VoxelMaterial, VoxelMaterials};
use voxel_state::{AfterLoading, GameState};
use voxel_world::{
    ChunkMap, Edited, EditedChunks, Generator, ReadVoxels, StreamingConfig,
    VoxelReader, VoxelWorld, VoxelWorldPlugin, WorldgenConfig,
};

/// A headless game with production assets and a stationary camera between input events.
struct FenceScene(App);

impl FenceScene {
    /// Loads the real pack and waits for player creation.
    fn new() -> Self {
        Self::with_terrain(|_| {})
    }

    /// Adjusts the loaded terrain settings before the world captures its generator.
    fn with_terrain(configure: impl FnOnce(&mut WorldgenConfig)) -> Self {
        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            AssetPlugin {
                file_path: concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets")
                    .to_owned(),
                ..default()
            },
            ImagePlugin::default(),
            StatesPlugin,
            InputPlugin,
            TransformPlugin,
        ));
        app.init_asset::<Mesh>()
            .init_asset::<VoxelMaterial>()
            .init_asset::<ShaderBuffer>()
            .register_asset_loader(ImageLoader::new(
                CompressedImageFormats::empty(),
            ))
            .init_resource::<VoxelMaterials>()
            .insert_resource(
                StreamingConfig::builder()
                    .radius(1)
                    .unload_margin(0)
                    .max_in_flight(12)
                    .build(),
            )
            .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::ZERO))
            // Hold world entry until the fixture has applied its terrain overrides.
            .insert_resource(AfterLoading(GameState::Title))
            .add_plugins((
                VoxelAssetsPlugin,
                VoxelWorldPlugin,
                voxel_ui::VoxelUiPlugin,
                VoxelPlayerPlugin,
            ));
        app.finish();
        app.cleanup();
        let mut scene = Self(app);
        scene.wait_for(|s| s.0.world().contains_resource::<Generator>());
        let generator = scene.0.world().resource::<Generator>();
        let mut config = generator.config().clone();
        configure(&mut config);
        if config != *generator.config() {
            let registry = &scene.0.world().resource::<Blocks>().0;
            let terrain = Generator::from_config(config, registry)
                .expect("test terrain settings");
            scene.0.insert_resource(terrain);
        }
        scene
            .0
            .world_mut()
            .resource_mut::<NextState<GameState>>()
            .set(GameState::InGame);
        scene.wait_for(|s| {
            s.0.world_mut()
                .query::<&Player>()
                .iter(s.0.world())
                .next()
                .is_some()
        });
        assert_eq!(
            *scene.0.world().resource::<State<GameState>>().get(),
            GameState::InGame
        );
        // This building fixture supplies finite materials in the original fixture slots.
        let bar = scene.0.world().resource::<voxel_assets::Hotbar>().0.clone();
        let mut bag = scene
            .0
            .world_mut()
            .resource_mut::<voxel_player::Inventory>();
        // Leave the final slot empty so gate use can also be exercised empty-handed.
        for block in bar.into_iter().take(8) {
            for _ in 0..4 {
                assert!(bag.collect_one(Item::new(block, 64)));
            }
        }
        scene
    }

    /// Advances real asset/worker tasks until the requested world state exists.
    fn wait_for(&mut self, mut done: impl FnMut(&mut Self) -> bool) {
        let start = Instant::now();
        while !done(self) {
            assert!(
                start.elapsed() < Duration::from_secs(20),
                "streaming did not settle"
            );
            self.0.update();
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// Moves the player and aims at a world point using the production camera systems.
    fn aim(&mut self, feet: Vec3, at: Vec3) {
        let dir = (at - feet - Vec3::Y * Player::EYE_HEIGHT).normalize();
        let world = self.0.world_mut();
        for (mut pos, mut look) in world
            .query::<(&mut PhysicsPos, &mut Look)>()
            .iter_mut(world)
        {
            pos.prev = feet;
            pos.curr = feet;
            look.yaw = (-dir.x).atan2(-dir.z);
            look.pitch = dir.y.asin();
        }
        self.0.update();
        self.0.update();
    }

    /// Sends one actual click, verifying the ray hit before either action executes.
    fn click(&mut self, button: MouseButton, expected_hit: IVec3) {
        assert_eq!(
            self.0.world().resource::<Target>().0.map(|h| h.cell),
            Some(expected_hit)
        );
        for state in [ButtonState::Pressed, ButtonState::Released] {
            self.0.world_mut().write_message(MouseButtonInput {
                button,
                state,
                window: Entity::PLACEHOLDER,
            });
            self.0.update();
        }
    }

    /// Reads a cell through the public world view, including unavailable chunks.
    fn block(&mut self, cell: IVec3) -> Option<BlockId> {
        self.0
            .world_mut()
            .run_system_once(move |w: VoxelReader<'_, '_>| w.block(cell))
            .expect("voxel reader system runs")
    }

    /// Edits a cell through the same entry point used by world tools.
    fn put(&mut self, cell: IVec3, id: BlockId) {
        self.0
            .world_mut()
            .run_system_once(move |mut w: VoxelWorld<'_, '_>| {
                w.set_block(cell, id)
            })
            .expect("voxel edit system runs")
            .expect("cell is loaded");
    }

    /// Selects the block using the same physical number key as the windowed game.
    fn select(&mut self, key: KeyCode) {
        for state in [ButtonState::Pressed, ButtonState::Released] {
            self.0.world_mut().write_message(KeyboardInput {
                key_code: key,
                logical_key: Key::Unidentified(NativeKey::Unidentified),
                state,
                repeat: false,
                text: None,
                window: Entity::PLACEHOLDER,
            });
            self.0.update();
        }
    }

    /// Selects the hotbar block and places it on top of the support from the south.
    fn place(&mut self, key: KeyCode, cell: IVec3) {
        let top = cell.as_vec3() + Vec3::new(0.5, 0., 0.5);
        self.select(key);
        self.aim(top + Vec3::new(0., 0.25, 2.0), top);
        self.click(MouseButton::Right, cell - IVec3::Y);
    }

    /// Checks a stored block property after placement, use or neighbor updates.
    fn check(&mut self, cell: IVec3, key: &str, expected: &str) {
        let id = self.block(cell).expect("cell loaded");
        assert_eq!(
            self.0.world().resource::<Blocks>().0.property(id, key),
            Some(expected)
        );
    }

    /// Sweeps a player through the gate at the given lateral offset and foot height.
    fn blocks_passage(&mut self, cell: IVec3, x: f32, height: f32) -> bool {
        self.0
            .world_mut()
            .run_system_once(move |w: VoxelReader<'_, '_>| {
                let p = cell.as_vec3() + Vec3::new(x, height, 1.5);
                let body = Aabb {
                    min: p - Vec3::new(0.3, 0., 0.3),
                    max: p + Vec3::new(0.3, 1.8, 0.3),
                };
                VoxelCollider::new(&w.view())
                    .sweep(body, -2.0 * Vec3::Z)
                    .blocked
                    .z
            })
            .expect("collision query runs")
    }
}

/// Walking climbs the shipped bottom slab, then stops at the adjoining closed gate.
#[test]
fn walking_steps_onto_a_bottom_slab_and_stops_at_a_gate() {
    let mut scene = FenceScene::new();
    let slab_cell = IVec3::new(8, 120, 9);
    let feet = slab_cell.as_vec3() + Vec3::new(0.5, 0.0, 1.5);
    scene.aim(feet, feet + Vec3::Y * Player::EYE_HEIGHT - Vec3::Z);
    scene.wait_for(|s| s.block(slab_cell).is_some());
    let registry = &scene.0.world().resource::<Blocks>().0;
    let id = |name| {
        registry
            .default_state(registry.block_by_name(name).expect("shipped block"))
    };
    let (stone, slab, gate) = (id("stone"), id("stone_slab"), id("fence_gate"));
    assert_eq!(registry.property(slab, "half"), Some("bottom"));
    for z in 8..=10 {
        scene.put(IVec3::new(8, 119, z), stone);
    }
    scene.put(slab_cell, slab);
    scene.put(slab_cell - IVec3::Z, gate);
    scene.0.insert_resource(TimeUpdateStrategy::ManualDuration(
        Duration::from_secs_f64(1.0 / 64.0),
    ));
    scene
        .0
        .world_mut()
        .resource_mut::<ButtonInput<KeyCode>>()
        .press(KeyCode::KeyW);
    for _ in 0..64 {
        scene.0.update();
    }
    let world = scene.0.world_mut();
    let (pos, ground) = world
        .query::<(&PhysicsPos, &OnGround)>()
        .single(world)
        .expect("single player");
    assert!((pos.curr.y - 120.5).abs() < 0.001, "feet at {}", pos.curr);
    assert!((pos.curr.z - 8.925).abs() < 0.001, "feet at {}", pos.curr);
    assert!(ground.0);
}

/// Builds at intersecting chunk boundaries, uses a gate, and reconciles a fence on reload.
#[test]
fn place_use_and_reload_connected_fences() {
    let mut scene = FenceScene::new();
    let west = IVec3::new(31, 127, 8);
    let gate = west + IVec3::X;
    let east = gate + IVec3::X;
    let centre = gate.as_vec3() + Vec3::new(0.5, 0.5, 0.5);
    scene.aim(centre + Vec3::Z * 2., centre);
    // The gate is at y=127. Collision queries also need the chunk containing the player's head.
    scene.wait_for(|s| {
        [west, east, west + IVec3::Y, east + IVec3::Y]
            .into_iter()
            .all(|cell| s.block(cell).is_some())
    });
    let registry = &scene.0.world().resource::<Blocks>().0;
    let stone =
        registry.default_state(registry.block_by_name("stone").unwrap());
    for cell in [west, gate, east] {
        scene.put(cell - IVec3::Y, stone);
    }
    scene.place(KeyCode::Digit2, west);
    scene.place(KeyCode::Digit6, gate);
    scene.place(KeyCode::Digit2, east);
    scene.check(west, "east", "true");
    scene.check(east, "west", "true");
    scene.check(gate, "facing", "north");
    scene.check(gate, "open", "false");
    assert!(scene.blocks_passage(gate, 0.5, 0.));
    assert!(scene.blocks_passage(gate, 0.5, 1.27));

    // Aim at a real model element, which remains selectable with movement collision disabled.
    let closed = scene.block(gate).unwrap();
    let model = &scene
        .0
        .world()
        .resource::<Blocks>()
        .0
        .state(closed)
        .selection;
    let target = gate.as_vec3() + (model[0].min + model[0].max) * 0.5;
    scene.aim(target + Vec3::Z * 2. - Vec3::Y * Player::EYE_HEIGHT, target);
    scene.click(MouseButton::Right, gate);
    scene.check(gate, "open", "true");
    assert_eq!(
        scene
            .0
            .world()
            .resource::<voxel_player::Inventory>()
            .stack(1)
            .unwrap()
            .count,
        2
    );
    scene.select(KeyCode::Digit9);
    assert!(
        scene
            .0
            .world()
            .resource::<voxel_player::Inventory>()
            .stack(8)
            .is_none()
    );
    for x in [0.31, 0.5, 0.69] {
        assert!(!scene.blocks_passage(gate, x, 0.));
    }
    assert!(!scene.blocks_passage(gate, 0.5, 1.27));
    scene.check(west, "east", "true");
    assert_eq!(scene.block(gate + IVec3::Z), Some(BlockId::AIR));
    let open = scene.block(gate).unwrap();
    let model = &scene.0.world().resource::<Blocks>().0.state(open).selection;
    let target = gate.as_vec3() + (model[0].min + model[0].max) * 0.5;
    // A player inside the closing barrier consumes the click without changing the gate.
    scene.aim(centre - Vec3::Y * 0.5, target);
    scene.click(MouseButton::Right, gate);
    scene.check(gate, "open", "true");
    scene.aim(target + Vec3::Z * 2. - Vec3::Y * Player::EYE_HEIGHT, target);
    // A closing gate must move a dropped stack out of its tall collision shape.
    let drop = voxel_world::DroppedItem::new(
        voxel_player::ItemStack::new(
            Item::new(
                scene
                    .0
                    .world()
                    .resource::<Blocks>()
                    .0
                    .block_by_name("stone")
                    .unwrap(),
                64,
            ),
            3,
        ),
        gate.as_vec3() + Vec3::new(0.5, 1.2, 0.5),
        Vec3::ZERO,
    )
    .unwrap()
    .spawn(&mut scene.0.world_mut().commands());
    scene.0.world_mut().flush();
    scene.click(MouseButton::Right, gate);
    scene.check(gate, "open", "false");
    let closed = scene.block(gate).unwrap();
    let item = scene
        .0
        .world()
        .get::<voxel_world::DroppedItem>(drop)
        .unwrap();
    let bounds = Aabb {
        min: item.position() - Vec3::splat(0.15),
        max: item.position() + Vec3::splat(0.15),
    };
    assert_eq!(item.stack().count, 3);
    assert!(
        scene
            .0
            .world()
            .resource::<Blocks>()
            .0
            .state(closed)
            .collision
            .iter()
            .all(|b| !b.translated(gate.as_vec3()).intersects(&bounds))
    );
    // The building fixture freezes physics to keep the player at the chosen eye position.
    // Advance the virtual mining clock by the shipped gate duration without moving the player.
    scene.0.world_mut().write_message(MouseButtonInput {
        button: MouseButton::Left,
        state: ButtonState::Pressed,
        window: Entity::PLACEHOLDER,
    });
    scene.0.update();
    scene
        .0
        .world_mut()
        .resource_mut::<Time<Virtual>>()
        .advance_by(Duration::from_secs(3));
    scene.0.update();
    scene.0.world_mut().write_message(MouseButtonInput {
        button: MouseButton::Left,
        state: ButtonState::Released,
        window: Entity::PLACEHOLDER,
    });
    scene.0.update();
    scene.check(west, "east", "false");
    scene.check(east, "west", "false");

    // The east chunk retains the last known connection while absent. On return it
    // must see that the west fence was removed, even when restored from EditedChunks.
    scene.place(KeyCode::Digit2, gate);
    scene.check(gate, "west", "true");
    let away = Vec3::new(-50., 127., 8.);
    scene.aim(away, away + Vec3::NEG_Z);
    scene.wait_for(|s| s.block(gate).is_none() && s.block(west).is_some());
    scene.put(west, BlockId::AIR);
    scene.aim(centre + Vec3::Z * 2., centre);
    scene.wait_for(|s| s.block(gate).is_some());
    scene.check(gate, "west", "false");
    scene.check(gate, "east", "true");
}

/// Placing a cube below the player's feet must also leave room for a neighboring fence arm.
#[test]
fn placement_rejects_an_arm_growing_into_the_player() {
    let mut scene = FenceScene::new();
    let fence = IVec3::new(31, 127, 8);
    let target = fence + IVec3::X;
    let feet = target.as_vec3() + Vec3::new(0.02, 1.1, 0.5);
    let support = target - IVec3::Y;
    let top = target.as_vec3() + Vec3::new(0.3, 0., 0.5);
    scene.aim(feet, top);
    scene.wait_for(|s| s.block(fence).is_some() && s.block(target).is_some());
    let registry = &scene.0.world().resource::<Blocks>().0;
    let stone =
        registry.default_state(registry.block_by_name("stone").unwrap());
    let post = registry.default_state(registry.block_by_name("fence").unwrap());
    scene.put(support, stone);
    scene.put(fence, post);
    scene.select(KeyCode::Digit3);
    scene.aim(feet, top);
    scene.click(MouseButton::Right, support);
    assert_eq!(scene.block(target), Some(BlockId::AIR));
    scene.check(fence, "east", "false");

    // The same placement succeeds once the player steps outside the new arm.
    scene.place(KeyCode::Digit3, target);
    assert_eq!(scene.block(target), Some(stone));
    scene.check(fence, "east", "true");
}

/// Recomputable connections in generated terrain never enter the edited-chunk cache.
#[test]
fn generated_fences_reconnect_without_retaining_unedited_chunks() {
    let mut scene = FenceScene::with_terrain(|config| {
        config.snow_line = i32::MIN;
        config.blocks.snow = "fence".parse().unwrap();
        config.detail_frequency = 0.;
        config.height_spline = vec![[-1., 42.], [1., 42.]];
    });
    let height = scene
        .0
        .world()
        .resource::<Generator>()
        .0
        .surface_height(31, 8);
    let west = IVec3::new(31, height, 8);
    let east = west + IVec3::X;
    let feet = east.as_vec3() + Vec3::Y * 3.;
    scene.aim(feet, feet + Vec3::NEG_Z);
    scene.wait_for(|s| s.block(west).is_some() && s.block(east).is_some());
    scene.check(west, "east", "true");
    scene.check(east, "west", "true");
    let west_chunk = ChunkPos::from_world(west).0;
    let east_chunk = ChunkPos::from_world(east).0;
    let loaded = scene.0.world().resource::<ChunkMap>();
    for chunk in [west_chunk, east_chunk] {
        assert!(scene.0.world().get::<Edited>(loaded.0[&chunk]).is_none());
    }

    // Removing the neighbor changes both states but only the explicit edit needs retaining.
    scene.put(east, BlockId::AIR);
    scene.check(west, "east", "false");
    let away = feet + Vec3::X * 192.;
    scene.aim(away, away + Vec3::NEG_Z);
    scene.wait_for(|s| s.block(west).is_none() && s.block(east).is_none());
    let cached = &scene.0.world().resource::<EditedChunks>().0;
    assert!(cached.contains_key(&east_chunk));
    assert!(!cached.contains_key(&west_chunk));
    scene.aim(feet, feet + Vec3::NEG_Z);
    scene.wait_for(|s| s.block(west).is_some() && s.block(east).is_some());
    scene.check(west, "east", "false");
}
