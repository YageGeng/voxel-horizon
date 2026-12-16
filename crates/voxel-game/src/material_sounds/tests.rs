//! Exercise the shipped material table, motion boundaries and mixer without a physical device.

use std::{
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};

use bevy::{
    ecs::system::RunSystemOnce,
    image::{CompressedImageFormats, ImageLoader},
    render::storage::ShaderBuffer,
    state::app::StatesPlugin,
    time::TimeUpdateStrategy,
};
use voxel_assets::{ContentRules, SoundBank, VoxelAssetsPlugin};
use voxel_audio::VoxelAudioPlugin;
use voxel_block::Face;
use voxel_chunk::{Chunk, ChunkPos};
use voxel_core::DayTime;
use voxel_player::{CameraMode, LocalPlayer, OnGround, PhysicsPos, Velocity};
use voxel_world::{ChunkData, ChunkMap};

use super::{surface::Ground, *};

/// Install real collision boxes without generating terrain or scheduling a mesh.
fn install(world: &mut World, position: ChunkPos, chunk: Chunk) {
    let id = world.spawn(ChunkData(Arc::new(chunk))).id();
    world.resource_mut::<ChunkMap>().0.insert(position, id);
}

/// Compile every action for the shipped states, with specific snow and tool tags taking priority.
#[test]
fn pack_tags_classify_materials_but_never_water_or_missing_states() {
    let pack = ContentRules::load_dir(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/content"),
    )
    .unwrap();
    let blocks = pack.blocks.0.as_ref();
    let table = Materials::from(blocks);
    for (surface, names) in [
        (
            "wood",
            &[
                "oak_log",
                "birch_wood",
                "chest",
                "oak_fence",
                "maple_planks",
            ][..],
        ),
        (
            "earth",
            &[
                "dirt",
                "sand",
                "grass",
                "reed",
                "oak_leaves",
                "veloren_flora[source_sprite=Seagrass]",
            ][..],
        ),
        (
            "snow",
            &["snow", "snowy_grass", "veloren_snow", "veloren_art_snow"][..],
        ),
        (
            "stone",
            &["stone", "glass", "stone_slab", "furnace", "iron_ore"][..],
        ),
    ] {
        for name in names {
            let id = blocks.state_by_name(name).expect(name);
            for action in ["step", "land", "hit", "break", "place"] {
                let event = table.event(id, action).expect(name);
                assert_eq!(
                    event.to_string(),
                    format!("horizon:material.{action}.{surface}")
                );
            }
        }
    }
    for state in [
        BlockId::AIR,
        BlockId(u16::MAX),
        blocks.state_by_name("water[level=7]").unwrap(),
    ] {
        assert!(table.event(state, "step").is_none());
    }
}

/// Top faces, not the occupied voxel alone, select the sound at seams and on partial blocks.
#[test]
fn support_uses_overlap_height_and_stable_cell_order() {
    let pack = ContentRules::load_dir(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/content"),
    )
    .unwrap();
    let id = |name| pack.blocks.0.state_by_name(name).expect(name);
    let (wood, stone, slab, fence) = (
        id("oak_planks"),
        id("stone"),
        id("stone_slab[half=bottom]"),
        id("oak_fence"),
    );
    let mut world = World::new();
    world.insert_resource(pack.blocks);
    world.init_resource::<ChunkMap>();
    let mut chunk = Chunk::Uniform(BlockId::AIR);
    for (x, state) in [(0, wood), (1, stone), (2, slab), (3, fence)] {
        chunk.set(ChunkPos::from_world(IVec3::new(x, 0, 0)).1, state);
    }
    install(&mut world, ChunkPos::default(), chunk);
    world
        .run_system_once(move |ground: Ground<'_, '_>| {
            let support = |x, y| ground.contact(Vec3::new(x, y, 0.5));
            assert_eq!(support(1., 1.).unwrap().0, wood);
            assert_eq!(support(1.1, 1.).unwrap().0, stone);
            assert_eq!(
                support(2.5, 0.5 + voxel_physics::Sweep::SKIN).unwrap().0,
                slab
            );
            assert!(support(2.5, 1.).is_none());
            let (state, point) = support(3.5, 1.5).expect("fence top");
            assert_eq!(state, fence);
            assert!((point.y - 1.54).abs() < 1e-5);
            assert!(support(3.5, 1.54).is_none());
            assert!(support(-1., 1.).is_none());
            assert!(support(32.5, 1.).is_none());
        })
        .unwrap();
}

/// Assemble the real mixer and assets with a listener, an unbounded clock and a two-chunk walk.
fn client() -> App {
    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins,
        AssetPlugin {
            file_path: concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets")
                .into(),
            ..default()
        },
        ImagePlugin::default(),
        TransformPlugin,
        StatesPlugin,
        VoxelAssetsPlugin,
        VoxelAudioPlugin,
        MaterialAudioPlugin,
    ))
    .init_asset::<ShaderBuffer>()
    .register_asset_loader(ImageLoader::new(CompressedImageFormats::empty()))
    .init_resource::<CameraMode>()
    .init_resource::<ChunkMap>();
    DayTime::configure(&mut app);
    app.finish();
    app.cleanup();
    let deadline = Instant::now() + Duration::from_secs(15);
    while *app.world().resource::<State<GameState>>().get() != GameState::InGame
    {
        assert!(Instant::now() < deadline, "loading material pack");
        app.update();
        std::thread::yield_now();
    }
    let world = app.world_mut();
    world.spawn((
        Camera::default(),
        CameraPose::default(),
        voxel_audio::GAME_LISTENER,
    ));
    let stone = world.resource::<Blocks>().0.state_by_name("stone").unwrap();
    for x in [-1, 0] {
        install(world, ChunkPos(IVec3::new(x, 0, 0)), Chunk::Uniform(stone));
    }
    app
}

/// Count the voices actually reaching playback across render rates, including three ticks per frame.
#[test]
fn walking_cadence_uses_fixed_ticks_instead_of_display_frames() {
    #[derive(Default, Resource)]
    struct Count(usize);
    let mut app = client();
    app.init_resource::<Count>()
        .add_observer(
            |_: On<'_, '_, Add<VoiceVolume>>, mut count: ResMut<'_, Count>| {
                count.0 += 1
            },
        )
        .add_systems(
            FixedUpdate,
            (|mut bodies: Query<
                '_,
                '_,
                &mut PhysicsPos,
                With<LocalPlayer>,
            >| {
                for mut pos in &mut bodies {
                    pos.prev = pos.curr;
                    pos.curr.x = (pos.curr.x + 0.15).min(8.25);
                }
            })
            .in_set(PlayerSet::Physics),
        );
    for fps in [10, 30, 60, 144] {
        let start = Vec3::new(-8.25, 1., 0.5);
        let player = app
            .world_mut()
            .spawn((
                Player,
                LocalPlayer,
                OnGround(true),
                PhysicsPos {
                    prev: start,
                    curr: start,
                },
            ))
            .id();
        app.insert_resource(TimeUpdateStrategy::ManualDuration(
            Duration::from_secs_f64(1. / f64::from(fps)),
        ));
        app.world_mut().resource_mut::<Count>().0 = 0;
        for _ in 0..fps * 5 {
            app.update();
        }
        let steps = app.world().resource::<Count>().0;
        assert!(steps.abs_diff(10) <= 1, "{fps} FPS: {steps} steps");
        app.world_mut().despawn(player);
    }
}

/// One contact per mining beat, a success overrides a hit, and muted actions never queue for later.
#[test]
fn mining_priority_bus_gain_and_unavailable_output() {
    let mut app = client();
    let world = app.world_mut();
    let cell = IVec3::new(1, 0, 1);
    let state = world.resource::<Blocks>().0.state_by_name("stone").unwrap();
    let point = cell.as_vec3() + Vec3::new(0.5, 1., 0.5);
    let hit = MiningDebris::Hit {
        state,
        point,
        face: Face::Up,
    };
    let edit = BlockCommitted::Break { cell, state };
    world.trigger(MiningDebris::Chips {
        state,
        point,
        away: Vec3::Y,
    });
    world.trigger(MiningDebris::Break { cell, state });
    assert!(world.resource::<Impacts>().pending.is_empty());
    world.trigger(hit);
    world.insert_resource(
        SoundMix::builder()
            .master(0.5)
            .ambient(0.)
            .effects(0.4)
            .build(),
    );
    world.run_schedule(PostUpdate);
    let gain = |world: &World, id: VoiceId| {
        world
            .get::<PlaybackSettings>(id.entity())
            .unwrap()
            .volume
            .to_linear()
    };
    let [(first, _)] = world.resource::<Impacts>().active.as_slice() else {
        panic!("one hit")
    };
    let first = *first;
    assert!((gain(world, first) - 0.06).abs() < 1e-6);
    assert_eq!(
        world.get::<Transform>(first.entity()).unwrap().translation,
        point
    );
    world.trigger(hit);
    world.trigger(edit);
    world.trigger(hit);
    world.run_schedule(PostUpdate);
    let active = &world.resource::<Impacts>().active;
    assert_eq!(active.len(), 2);
    let (second, _) = *active.last().unwrap();
    assert!((gain(world, second) - 0.136).abs() < 1e-6);
    world.resource_mut::<SoundMix>().effects = 0.;
    world.trigger(BlockCommitted::Place { cell, state });
    world.run_schedule(PostUpdate);
    assert!(world.resource::<Impacts>().pending.is_empty());
    assert_eq!(world.resource::<Impacts>().active.len(), 2);
    assert_eq!(gain(world, second).to_bits(), 0f32.to_bits());
    world.resource_mut::<SoundMix>().effects = 1.;
    world.run_schedule(PostUpdate);
    assert_eq!(world.resource::<Impacts>().active.len(), 2);
    assert!((gain(world, second) - 0.34).abs() < 1e-6);
    for _ in 0..3 {
        app.update();
    }
    let world = app.world_mut();
    assert!(world.resource::<Impacts>().active.is_empty());
    world.insert_resource(SoundBank::default());
    for _ in 0..3 {
        world.trigger(hit);
        world.run_schedule(PostUpdate);
    }
    assert_eq!(world.resource::<Impacts>().missing.len(), 1);
    // Some embedded clients reuse a body across state changes. Neither a missing
    // event nor a movement suppression window should leak into the next world.
    let player = world.spawn(Player).id();
    let now = world.resource::<Time<Real>>().elapsed();
    world
        .get_mut::<MovementSounds>(player)
        .unwrap()
        .record(MovementCue::Step, now);
    world
        .resource_mut::<NextState<GameState>>()
        .set(GameState::Title);
    world.run_schedule(StateTransition);
    assert!(world.resource::<Impacts>().missing.is_empty());
    assert!(
        !world
            .get::<MovementSounds>(player)
            .unwrap()
            .recent(MovementCue::Step, now)
    );
}

/// Drive pre/post systems around a synthetic collision, including an authoritative rewind
/// between boundaries. A rewind must disarm a pending fall before replay can manufacture sound.
#[test]
fn corrections_teleports_and_unloaded_feet_do_not_land() {
    let mut app = client();
    let world = app.world_mut();
    let feet = Vec3::new(1.5, 1., 0.5);
    let player = world
        .spawn((
            Player,
            LocalPlayer,
            OnGround(true),
            PhysicsPos {
                prev: feet,
                curr: feet,
            },
        ))
        .id();
    let step = |world: &mut World, to: Vec3, speed: f32| {
        world
            .resource_mut::<Time<Fixed>>()
            .advance_by(DayTime::TICK);
        world.run_system_once(Gait::before).unwrap();
        let prev = world.get::<PhysicsPos>(player).unwrap().curr;
        world.entity_mut(player).insert((
            PhysicsPos { prev, curr: to },
            Velocity(Vec3::NEG_Y * speed),
            OnGround(speed == 0.),
        ));
        world.run_system_once(Gait::local).unwrap();
        world.resource_mut::<Impacts>().pending.pop()
    };
    for cause in ["correction", "teleport", "unload", "spectator", "normal"] {
        assert!(step(world, feet, 0.).is_none());
        assert!(step(world, feet + Vec3::Y * 0.5, 5.).is_none());
        assert!(step(world, feet + Vec3::Y * 0.25, 9.).is_none());
        let mut dest = feet;
        let mut restored = None;
        match cause {
            "correction" => {
                world.get_mut::<PhysicsPos>(player).unwrap().curr.z += 0.01
            },
            "teleport" => dest.x += 0.51,
            "unload" => {
                restored = world
                    .resource_mut::<ChunkMap>()
                    .0
                    .remove(&ChunkPos::default())
            },
            "spectator" => world.insert_resource(CameraMode::Spectator),
            _ => {},
        }
        let sound = step(world, dest, 0.);
        assert_eq!(sound.is_some(), cause == "normal", "{cause}");
        if let Some(impact) = sound {
            assert!(matches!(
                impact.cause,
                Cause::Foot {
                    local: true,
                    kind: MovementCue::Land,
                    ..
                }
            ));
            assert!((impact.gain - (0.65 + 0.35 * 6. / 9.)).abs() < 1e-6);
        }
        if let Some(chunk) = restored {
            world
                .resource_mut::<ChunkMap>()
                .0
                .insert(ChunkPos::default(), chunk);
        }
        world.insert_resource(CameraMode::Player);
    }
}

/// Put one real interpolation snapshot on a remote player's presentation timeline.
fn snapshot(x: f32, z: f32) -> voxel_protocol::PlayerSnapshot {
    voxel_protocol::PlayerSnapshot::builder()
        .player_id(voxel_protocol::PlayerId::local())
        .position([x, 1., z])
        .velocity([4., 0., 0.])
        .on_ground(true)
        .yaw(0.)
        .pitch(0.)
        .build()
}

/// The interpolation delay, per-wearer model priority, visibility, reused entity slots
/// and a discontinuity in network history must not leak another player's cadence.
#[test]
fn interpolated_walkers_and_model_contacts_are_independent() {
    use crate::net::RemoteInterpolator;
    let mut app = client();
    app.add_systems(Update, RemoteInterpolator::update);
    app.insert_resource(TimeUpdateStrategy::ManualDuration(
        Duration::from_millis(25),
    ));
    let actors = [0.5, 1.5, 2.5].map(|z| {
        let mut timeline = RemoteInterpolator::default();
        let now = app.world().resource::<Time<Real>>().elapsed_secs_f64();
        for n in 0..=26 {
            timeline.push(
                now + f64::from(n) * 0.025,
                snapshot(0.5 + n as f32 / 10., z),
            );
        }
        app.world_mut()
            .spawn((
                Player,
                Transform::default(),
                Visibility::Inherited,
                timeline,
            ))
            .id()
    });
    let [model, walker, hidden] = actors;
    app.world_mut()
        .entity_mut(hidden)
        .insert(Visibility::Hidden);
    let mut heard = Vec::new();
    for _ in 0..32 {
        let now = app.world().resource::<Time<Real>>().elapsed();
        app.world_mut()
            .get_mut::<MovementSounds>(model)
            .unwrap()
            .record(MovementCue::Step, now);
        app.update();
        for (id, impact) in &app.world().resource::<Impacts>().active {
            if let Cause::Foot {
                player,
                kind: MovementCue::Step,
                local: false,
            } = impact.cause
                && !heard.contains(&(*id, player))
            {
                heard.push((*id, player));
            }
        }
    }
    assert!(
        matches!(heard.as_slice(), [(_, owner)] if *owner == walker),
        "{heard:?}"
    );
    app.world_mut().despawn(walker);
    let mut gap = RemoteInterpolator::default();
    for (t, x) in [(0., 0.), (0.4, 1.)] {
        gap.push(t, snapshot(x, 0.5));
    }
    assert!(!gap.continuous());
    let mut teleport = RemoteInterpolator::default();
    teleport.push(0., snapshot(0., 0.5));
    teleport.push(0.05, snapshot(1.8, 0.5));
    assert!(!teleport.continuous());
}

/// Catch-up ticks retain one landing per player even if a stride crossed its threshold first.
#[test]
fn landing_supersedes_a_step_in_the_same_render_frame() {
    let mut impacts = Impacts::default();
    let mut world = World::new();
    let first = world.spawn_empty().id();
    let second = world.spawn_empty().id();
    for (player, kind) in [
        (first, MovementCue::Step),
        (first, MovementCue::Land),
        (second, MovementCue::Step),
        (first, MovementCue::Step),
    ] {
        impacts.push(
            Impact::builder()
                .cause(Cause::Foot {
                    player,
                    kind,
                    local: player == first,
                })
                .point(Vec3::ZERO)
                .state(BlockId(1))
                .build(),
            None,
        );
    }
    let kinds: Vec<_> =
        impacts.pending.iter().map(|i| i.cause.action()).collect();
    assert_eq!(kinds, ["land", "step"]);
}

/// Limit contacts, preserve nearby footsteps and evict only a lower-priority material voice.
#[test]
fn bounded_playback_reserves_space_for_confirmations_and_landings() {
    let mut app = client();
    let world = app.world_mut();
    let state = world
        .resource::<Blocks>()
        .0
        .state_by_name("oak_planks")
        .unwrap();
    let contact = |world: &mut World, x: f32, kind| {
        let player = world.spawn(Player).id();
        world.resource_mut::<Impacts>().push(
            Impact::builder()
                .cause(Cause::Foot {
                    player,
                    kind,
                    local: false,
                })
                .point(Vec3::X * x)
                .state(state)
                .build(),
            Some(Vec3::ZERO),
        );
    };
    contact(world, 16.01, MovementCue::Step);
    world.run_schedule(PostUpdate);
    assert!(world.resource::<Impacts>().active.is_empty());
    for _ in 0..3 {
        for x in 1..=16 {
            contact(world, x as f32, MovementCue::Step);
        }
        // Overflow after the nearest footsteps have already been admitted.
        for _ in 0..24 {
            contact(world, 15., MovementCue::Step);
        }
        assert_eq!(world.resource::<Impacts>().pending.len(), 32);
        world.run_schedule(PostUpdate);
    }
    let active = &world.resource::<Impacts>().active;
    assert_eq!(active.len(), Impacts::MAX_ACTIVE);
    assert!(active.iter().all(|(_, i)| i.point.x <= 4.));
    contact(world, 15., MovementCue::Land);
    for _ in 0..5 {
        contact(world, 1., MovementCue::Step);
    }
    world.trigger(BlockCommitted::Place {
        cell: IVec3::X,
        state,
    });
    world.run_schedule(PostUpdate);
    let active = &world.resource::<Impacts>().active;
    assert_eq!(active.len(), Impacts::MAX_ACTIVE);
    assert!(active.iter().any(|(_, i)| matches!(i.cause, Cause::Place)));
    assert!(active.iter().any(|(_, i)| matches!(
        i.cause,
        Cause::Foot {
            kind: MovementCue::Land,
            ..
        }
    )));
    let closest = active.iter().filter(|(_, i)| i.point == Vec3::X).count();
    assert_eq!(closest, 5, "only two more steps fit after landing and edit");
    assert_eq!(world.query::<&VoiceVolume>().iter(world).count(), 12);
}

/// Report stable order statistics without making normal tests depend on CPU frequency.
fn report(label: &str, elapsed: &mut [Duration]) {
    elapsed.sort_unstable();
    let micros = |n: usize| {
        elapsed
            .get(elapsed.len() * n / 100)
            .expect("nonempty sample")
            .as_secs_f64()
            * 1e6
    };
    println!(
        "{label}, {} frames: median {:.3} us, p95 {:.3} us, p99 {:.3} us",
        elapsed.len(),
        micros(50),
        micros(95),
        micros(99)
    );
}

/// Replay a staggered 60 FPS crowd. Measure the production systems and their spawn commands,
/// excluding the pose driver, normal physics, HRTF convolution and sound device callback.
#[test]
#[ignore = "release CPU measurement of the client material and mix systems"]
fn material_audio_cpu_cost() {
    use crate::net::RemoteInterpolator;
    use std::collections::VecDeque;

    let mut app = client();
    let world = app.world_mut();
    let mut before = IntoSystem::into_system(Gait::before);
    let mut local = IntoSystem::into_system(Gait::local);
    let mut remote = IntoSystem::into_system(Gait::remote);
    let mut playback = IntoSystem::into_system(Playback::flush);
    before.initialize(world);
    local.initialize(world);
    remote.initialize(world);
    playback.initialize(world);
    let mut players = Vec::new();
    for i in 0..16 {
        let z = 0.5 + i as f32 * 0.5;
        let mut actor = world.spawn((
            Player,
            Visibility::Inherited,
            OnGround(true),
            Velocity(Vec3::X * 4.3),
        ));
        if i == 0 {
            actor.insert(LocalPlayer);
        } else {
            let mut timeline = RemoteInterpolator::default();
            timeline.push(0., snapshot(0., z));
            timeline.push(1. / 30., snapshot(4.3 / 30., z));
            actor.insert(timeline);
        }
        players.push((actor.id(), z));
    }
    let mut retire = VecDeque::new();
    let mut gait_times = Vec::new();
    let mut frame_times = Vec::new();
    let mut starts = 0;
    for frame in 0..10_256 {
        world
            .resource_mut::<Time<Real>>()
            .advance_by(Duration::from_secs_f64(1. / 60.));
        let fixed = frame % 2 == 0;
        let mut cost = Duration::ZERO;
        if fixed {
            world
                .resource_mut::<Time<Fixed>>()
                .advance_by(DayTime::TICK);
            let start = Instant::now();
            before.run((), world).unwrap();
            cost += start.elapsed();
        }
        // Bounce through the loaded seam and phase the walkers along the route.
        for (n, &(id, z)) in players.iter().enumerate() {
            if !fixed && n == 0 {
                continue;
            }
            let mut position = world.get_mut::<PhysicsPos>(id).unwrap();
            position.prev = position.curr;
            let phase =
                (frame as f32 * 4.3 / 60. + n as f32 * 0.37).rem_euclid(32.);
            position.curr = Vec3::new((phase - 16.).abs() - 8., 1., z);
        }
        let start = Instant::now();
        if fixed {
            local.run((), world).unwrap();
        }
        remote.run((), world).unwrap();
        cost += start.elapsed();
        let start = Instant::now();
        playback.run((), world).unwrap();
        let total = cost + start.elapsed();
        if frame >= 256 {
            gait_times.push(cost);
            frame_times.push(total);
        }
        // Simulate the end of 155 ms one-shots without scheduling a physical audio thread.
        for (id, _) in &world.resource::<Impacts>().active {
            if !retire.iter().any(|(_, voice)| voice == id) {
                retire.push_back((frame + 10, *id));
                starts += 1;
            }
        }
        while retire.front().is_some_and(|(at, _)| *at <= frame) {
            let (_, id) = retire.pop_front().unwrap();
            let _ = world.try_despawn(id.entity());
        }
    }
    assert!(starts > 1_000);
    println!("{starts} starts including 256 warm-up frames");
    report("16 walkers, gait only", &mut gait_times);
    report("16 walkers, gait plus playback", &mut frame_times);
}

/// Compare a full pending-voice remix against an idle PostUpdate without a device or disk access.
#[test]
#[ignore = "release CPU measurement of the saved mix bridge and 64 pending voices"]
fn saved_mix_cpu_cost() {
    use voxel_ui::GameSettings;
    let mut app = client();
    app.init_resource::<GameSettings>().add_systems(
        PostUpdate,
        crate::SavedSettings::apply_audio
            .before(MixVoices)
            .run_if(resource_changed::<GameSettings>),
    );
    let world = app.world_mut();
    world
        .run_system_once(|mut playback: AudioPlayback<'_, '_>| {
            for _ in 0..64 {
                let event: ResourceLocation =
                    "horizon:material.step.wood".parse().unwrap();
                playback
                    .play(SoundRequest::builder().source(event).build())
                    .unwrap();
            }
        })
        .unwrap();
    for changing in [false, true] {
        let mut elapsed = Vec::new();
        for n in 0..10_256 {
            if changing {
                world.resource_mut::<GameSettings>().audio.master =
                    if n % 2 == 0 { 1. } else { 0.5 };
            }
            let start = Instant::now();
            world.run_schedule(PostUpdate);
            if n >= 256 {
                elapsed.push(start.elapsed());
            }
        }
        assert_eq!(world.query::<&VoiceVolume>().iter(world).count(), 64);
        let expected = if changing { 0.21 } else { 0.42 };
        assert!(
            world.query::<&PlaybackSettings>().iter(world).all(|s| (s
                .volume
                .to_linear()
                - expected)
                .abs()
                < 1e-6)
        );
        report(
            if changing {
                "64 voices, changed mix"
            } else {
                "64 voices, idle"
            },
            &mut elapsed,
        );
    }
}
