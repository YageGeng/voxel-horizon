//! Exercise the shipped material table, motion boundaries and mixer without a physical device.

use std::{
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};

use bevy::{ecs::system::RunSystemOnce, prelude::*, time::TimeUpdateStrategy};
use voxel_assets::{Blocks, ContentRules, SoundBank};
use voxel_audio::{
    AudioPlayback, MixVoices, SoundMix, SoundRequest, VoiceVolume,
};
use voxel_block::{BlockId, Face};
use voxel_chunk::{Chunk, ChunkPos};
use voxel_core::{DayTime, GameState, ResourceLocation};
use voxel_game::{
    MaterialAudioPlugin, MaterialSounds, SavedSettings, net::RemoteInterpolator,
};
use voxel_player::{
    BlockCommitted, CameraMode, LocalPlayer, MovementCue, MovementSounds,
    OnGround, PhysicsPos, Player, PlayerSet, Velocity,
};
use voxel_scene::MiningDebris;
use voxel_world::{ChunkData, ChunkMap};

use super::audio_client;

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
    let table = MaterialSounds::from(blocks);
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
    let mut app = client(false);
    let world = app.world_mut();
    let blocks = &world.resource::<Blocks>().0;
    let id = |name| blocks.state_by_name(name).expect(name);
    let (wood, stone, slab, fence) = (
        id("oak_planks"),
        id("stone"),
        id("stone_slab[half=bottom]"),
        id("oak_fence"),
    );
    let mut chunk = Chunk::Uniform(BlockId::AIR);
    for (x, state) in [(0, wood), (1, stone), (2, slab), (3, fence)] {
        chunk.set(ChunkPos::from_world(IVec3::new(x, 0, 0)).1, state);
    }
    install(world, ChunkPos::default(), chunk);
    world
        .resource_mut::<ChunkMap>()
        .0
        .remove(&ChunkPos(IVec3::NEG_X));
    // The emitter sits at the midpoint of the winning top face. At equal overlap, the
    // selected side of the seam distinguishes the wooden contact from the stone one.
    let mut support = |x, y| {
        let feet = Vec3::new(x, y, 0.5);
        let id = world
            .spawn((
                Player,
                LocalPlayer,
                PhysicsPos {
                    prev: feet,
                    curr: feet,
                },
            ))
            .id();
        for (dy, speed) in [(0., 0.), (0.5, 5.), (0.25, 9.), (0., 0.)] {
            world
                .entity_mut(id)
                .insert(Sweep(feet + Vec3::Y * dy, speed));
            tick(world);
        }
        world.run_schedule(PostUpdate);
        world.despawn(id);
        let contacts = voices(world);
        assert!(contacts.len() <= 1);
        contacts.first().map(|&(voice, point, _)| {
            world.despawn(voice);
            point
        })
    };
    assert!(support(1., 1.).unwrap().x < 1.);
    assert!(support(1.1, 1.).unwrap().x > 1.);
    let slab = support(2.5, 0.5 + voxel_physics::Sweep::SKIN).unwrap();
    assert!((slab.y - 0.54).abs() < 1e-5);
    assert!(support(2.5, 1.).is_none());
    let point = support(3.5, 1.5).expect("fence top");
    assert!((point.y - 1.54).abs() < 1e-5);
    assert!(support(3.5, 1.54).is_none());
    assert!(support(-1., 1.).is_none());
    assert!(support(32.5, 1.).is_none());
}

/// Synthetic collision output delivered between the plugin's real pre- and post-physics systems.
#[derive(Component)]
struct Sweep(Vec3, f32);

impl Sweep {
    /// Update the public motion components in the same order as a completed local sweep.
    fn apply(
        mut bodies: Query<
            '_,
            '_,
            (&Self, &mut PhysicsPos, &mut Velocity, &mut OnGround),
        >,
    ) {
        for (sweep, mut pos, mut velocity, mut grounded) in &mut bodies {
            pos.prev = pos.curr;
            pos.curr = sweep.0;
            velocity.0 = Vec3::NEG_Y * sweep.1;
            grounded.0 = sweep.1 == 0.;
        }
    }
}

/// Complete a physics boundary without presenting an intermediate frame.
fn tick(world: &mut World) {
    world
        .resource_mut::<Time<Fixed>>()
        .advance_by(DayTime::TICK);
    world.run_schedule(FixedUpdate);
}

/// Read the actual positions and amplitudes delivered to the output backend.
fn voices(world: &mut World) -> Vec<(Entity, Vec3, f32)> {
    world.query_filtered::<(Entity, &Transform, &PlaybackSettings), With<VoiceVolume>>()
        .iter(world).map(|(id, transform, playback)| (id, transform.translation, playback.volume.to_linear())).collect()
}

/// Assemble a real listener and a two-chunk walk, optionally timing only the contact systems.
fn client(isolated: bool) -> App {
    let (mut app, _) = audio_client(MaterialAudioPlugin, isolated);
    app.add_systems(FixedUpdate, Sweep::apply.in_set(PlayerSet::Physics));
    let world = app.world_mut();
    let stone = world
        .resource::<Blocks>()
        .0
        .state_by_name("stone")
        .expect("shipped stone");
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
    let mut app = client(false);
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
    let mut app = client(false);
    let world = app.world_mut();
    let cell = IVec3::new(1, 0, 1);
    let state = world
        .resource::<Blocks>()
        .0
        .state_by_name("stone")
        .expect("shipped stone");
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
    world.run_schedule(PostUpdate);
    assert!(voices(world).is_empty());
    world.trigger(hit);
    world.insert_resource(
        SoundMix::builder()
            .master(0.5)
            .ambient(0.)
            .effects(0.4)
            .build(),
    );
    world.run_schedule(PostUpdate);
    let [(first, at, gain)] = voices(world)[..] else {
        panic!("one hit")
    };
    assert!((gain - 0.06).abs() < 1e-6);
    assert_eq!(at, point);
    world.trigger(hit);
    world.trigger(edit);
    world.trigger(hit);
    world.run_schedule(PostUpdate);
    let active = voices(world);
    assert_eq!(active.len(), 2);
    let &(second, position, gain) =
        active.iter().find(|(id, _, _)| *id != first).unwrap();
    assert!((gain - 0.136).abs() < 1e-6);
    assert_eq!(position, cell.as_vec3() + Vec3::splat(0.5));
    world.resource_mut::<SoundMix>().effects = 0.;
    world.trigger(BlockCommitted::Place { cell, state });
    world.run_schedule(PostUpdate);
    assert_eq!(voices(world).len(), 2);
    let gain = |world: &World| {
        world
            .get::<PlaybackSettings>(second)
            .unwrap()
            .volume
            .to_linear()
    };
    assert_eq!(gain(world).to_bits(), 0f32.to_bits());
    world.resource_mut::<SoundMix>().effects = 1.;
    world.run_schedule(PostUpdate);
    assert_eq!(voices(world).len(), 2);
    assert!((gain(world) - 0.34).abs() < 1e-6);
    for _ in 0..3 {
        app.update();
    }
    let world = app.world_mut();
    assert!(voices(world).is_empty());
    let bank = world.remove_resource::<SoundBank>().unwrap();
    world.init_resource::<SoundBank>();
    world.trigger(hit);
    world.run_schedule(PostUpdate);
    world.insert_resource(bank);
    // Even after the bank returns, a failed event stays suppressed for this world.
    for _ in 0..3 {
        world.trigger(hit);
        world.run_schedule(PostUpdate);
        assert!(voices(world).is_empty());
    }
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
    world
        .resource_mut::<NextState<GameState>>()
        .set(GameState::InGame);
    world.run_schedule(StateTransition);
    world.trigger(hit);
    world.run_schedule(PostUpdate);
    assert_eq!(voices(world).len(), 1);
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
    let mut app = client(false);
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
        world.entity_mut(player).insert(Sweep(to, speed));
        tick(world);
        world.run_schedule(PostUpdate);
        let contacts = voices(world);
        assert!(contacts.len() <= 1);
        contacts.first().copied()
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
        if let Some((voice, _, volume)) = sound {
            let now = world.resource::<Time<Real>>().elapsed();
            assert!(
                world
                    .get::<MovementSounds>(player)
                    .unwrap()
                    .recent(MovementCue::Land, now)
            );
            let gain = world.get::<VoiceVolume>(voice).unwrap().0;
            assert!((gain - (0.65 + 0.35 * 6. / 9.)).abs() < 1e-6);
            assert!((volume - 0.62 * gain).abs() < 1e-6);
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
    let mut app = client(false);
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
    let [model, _, hidden] = actors;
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
        for (id, point, volume) in voices(app.world_mut()) {
            assert!((volume - 0.42).abs() < 1e-6);
            if !heard.contains(&id) {
                assert_eq!(
                    point.z, 1.5,
                    "only the unsuppressed visible walker"
                );
                heard.push(id);
            }
        }
    }
    assert_eq!(heard.len(), 1);
    for id in actors {
        app.world_mut().despawn(id);
    }
    // Both discontinuities cover a full stride through small interpolated deltas.
    // Playing either one as continuous motion would create a false step on a reused slot.
    let now = app.world().resource::<Time<Real>>().elapsed_secs_f64();
    for (duration, end) in [(0.4, 2.), (0.18, 1.8)] {
        let mut gap = RemoteInterpolator::default();
        gap.push(now, snapshot(0., 0.5));
        gap.push(now + duration, snapshot(end, 0.5));
        app.world_mut().spawn((
            Player,
            Transform::default(),
            Visibility::Inherited,
            gap,
        ));
    }
    for _ in 0..24 {
        app.update();
        assert!(voices(app.world_mut()).is_empty());
    }
}

/// Catch-up ticks retain one landing per player even if a stride crossed its threshold first.
#[test]
fn landing_supersedes_a_step_in_the_same_render_frame() {
    let mut app = client(false);
    let world = app.world_mut();
    let [first, second] = [0.5, 4.5].map(|x| {
        let feet = Vec3::new(x, 1., 0.5);
        world
            .spawn((
                Player,
                LocalPlayer,
                PhysicsPos {
                    prev: feet,
                    curr: feet,
                },
                Sweep(feet, 0.),
            ))
            .id()
    });
    // Cross a stride with both players, then let just one land and take another step
    // before the renderer consumes the frame. A later step cannot replace that landing.
    for n in 0..=15 {
        let (height, speed) = match n {
            7 => (1.5, 5.),
            8 => (1.25, 12.),
            _ => (1., 0.),
        };
        let stride = n.min(6) + (n - 9).max(0);
        let x = 0.5 + stride as f32 * 0.3;
        world
            .entity_mut(first)
            .insert(Sweep(Vec3::new(x, height, 0.5), speed));
        world
            .entity_mut(second)
            .insert(Sweep(Vec3::new(4.5 + n.min(6) as f32 * 0.3, 1., 0.5), 0.));
        tick(world);
    }
    world.run_schedule(PostUpdate);
    let mut contacts = voices(world);
    contacts.sort_by(|a, b| a.1.x.total_cmp(&b.1.x));
    assert_eq!(contacts.len(), 2);
    assert!((contacts[0].1.x - 2.3).abs() < 1e-5);
    assert!((contacts[0].2 - 0.62).abs() < 1e-6);
    assert!((contacts[1].2 - 0.42).abs() < 1e-6);
    let now = world.resource::<Time<Real>>().elapsed();
    let mover = world.get::<MovementSounds>(first).unwrap();
    assert!(mover.recent(MovementCue::Land, now));
    assert!(!mover.recent(MovementCue::Step, now));
    assert!(
        world
            .get::<MovementSounds>(second)
            .unwrap()
            .recent(MovementCue::Step, now)
    );
}

/// Align a crowd's last stride and optional landing on one presentation boundary.
fn contacts(
    world: &mut World,
    walkers: impl IntoIterator<Item = f32>,
    edit: Option<BlockId>,
) {
    let mut actors = Vec::new();
    for x in walkers {
        let mut timeline = RemoteInterpolator::default();
        timeline.push(0., snapshot(x, 0.5));
        let id = world
            .spawn((Player, Visibility::Inherited, OnGround(true), timeline))
            .id();
        actors.push((id, x));
    }
    for n in 0..=6 {
        world
            .resource_mut::<Time<Real>>()
            .advance_by(Duration::from_millis(50));
        for (index, &(id, x)) in actors.iter().enumerate() {
            let falling = edit.is_some() && index == 0 && (4..6).contains(&n);
            let height = if falling {
                1. + (6 - n) as f32 * 0.2
            } else {
                1.
            };
            let pos = Vec3::new(x - (6 - n) as f32 * 0.3, height, 0.5);
            world.entity_mut(id).insert((
                PhysicsPos {
                    prev: pos,
                    curr: pos,
                },
                OnGround(!falling),
                Velocity(if falling {
                    Vec3::NEG_Y * 12.
                } else {
                    Vec3::ZERO
                }),
            ));
        }
        if n == 6
            && let Some(state) = edit
        {
            world.trigger(BlockCommitted::Place {
                cell: IVec3::X,
                state,
            });
        }
        world.run_schedule(PostUpdate);
    }
    for (id, _) in actors {
        world.despawn(id);
    }
}

/// Limit contacts, preserve nearby footsteps and evict only a lower-priority material voice.
#[test]
fn bounded_playback_reserves_space_for_confirmations_and_landings() {
    let mut app = client(false);
    let world = app.world_mut();
    let state = world
        .resource::<Blocks>()
        .0
        .state_by_name("oak_planks")
        .unwrap();
    // Equal-priority confirmations retain the newest 32 requests in submission order.
    for i in 0..40 {
        world.trigger(BlockCommitted::Place {
            cell: IVec3::new(i % 8, 0, i / 8),
            state,
        });
    }
    world.run_schedule(PostUpdate);
    let confirmed = voices(world);
    assert_eq!(confirmed.len(), 4);
    for (id, point, _) in confirmed {
        assert_eq!(point.z, 1.5);
        assert!(point.x < 4.);
        world.despawn(id);
    }
    contacts(world, [16.01], None);
    assert!(voices(world).is_empty());
    for batch in 1..=3 {
        contacts(
            world,
            (0..16).map(|x| x as f32 + 0.5).chain([15.; 24]),
            None,
        );
        let active = voices(world);
        assert_eq!(active.len(), 4 * batch);
        assert!(active.iter().all(|(_, point, _)| point.x <= 4.));
    }
    // Inject the edit on the exact frame of the landing and the competing footsteps.
    contacts(world, [15., 0.5, 0.5, 0.5, 0.5, 0.5], Some(state));
    let active = voices(world);
    assert_eq!(active.len(), 12);
    assert!(active.iter().any(|(_, at, gain)| (at.y - 0.5).abs() < 1e-6
        && (*gain - 0.53).abs() < 1e-6));
    assert!(
        active
            .iter()
            .any(|(_, at, gain)| at.x > 14. && (*gain - 0.62).abs() < 1e-6)
    );
    let closest = active
        .iter()
        .filter(|(_, at, _)| (at.x - 0.5).abs() < 1e-6)
        .count();
    assert_eq!(closest, 5, "only two more steps fit after landing and edit");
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

/// Measure the contact schedules and spawn commands for a staggered 60 FPS crowd.
/// The fixed tick includes one synthetic sweep. HRTF, device mixing and real physics are absent.
#[test]
#[ignore = "release CPU measurement of the client material and mix systems"]
fn material_audio_cpu_cost() {
    use std::collections::VecDeque;

    let mut app = client(true);
    let world = app.world_mut();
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
        // Bounce through the loaded seam and phase the walkers along the route.
        for (n, &(id, z)) in players.iter().enumerate() {
            if !fixed && n == 0 {
                continue;
            }
            let phase =
                (frame as f32 * 4.3 / 60. + n as f32 * 0.37).rem_euclid(32.);
            let feet = Vec3::new((phase - 16.).abs() - 8., 1., z);
            if n == 0 {
                world.entity_mut(id).insert(Sweep(feet, 0.));
            } else {
                let mut position = world.get_mut::<PhysicsPos>(id).unwrap();
                position.prev = position.curr;
                position.curr = feet;
            }
        }
        let start = Instant::now();
        if fixed {
            tick(world);
            if frame >= 256 {
                gait_times.push(start.elapsed());
            }
        }
        world.run_schedule(PostUpdate);
        if frame >= 256 {
            frame_times.push(start.elapsed());
        }
        // Simulate the end of 155 ms one-shots without scheduling a physical audio thread.
        for id in world
            .query_filtered::<Entity, With<VoiceVolume>>()
            .iter(world)
        {
            if !retire.iter().any(|(_, voice)| *voice == id) {
                retire.push_back((frame + 10, id));
                starts += 1;
            }
        }
        while retire.front().is_some_and(|(at, _)| *at <= frame) {
            let (_, id) = retire.pop_front().unwrap();
            let _ = world.try_despawn(id);
        }
    }
    assert!(starts > 1_000);
    println!("{starts} starts including 256 warm-up frames");
    report("local contact, fixed ticks", &mut gait_times);
    report("16 walkers, gait plus playback", &mut frame_times);
}

/// Compare a full pending-voice remix against an idle PostUpdate without a device or disk access.
#[test]
#[ignore = "release CPU measurement of the saved mix bridge and 64 pending voices"]
fn saved_mix_cpu_cost() {
    use voxel_ui::GameSettings;
    let mut app = client(false);
    app.init_resource::<GameSettings>().add_systems(
        PostUpdate,
        SavedSettings::apply_audio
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
