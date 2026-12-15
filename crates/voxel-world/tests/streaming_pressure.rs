//! Release stress test for end-to-end streaming. Run separately from timing-sensitive suites.
use bevy::{prelude::*, state::app::StatesPlugin, time::TimeUpdateStrategy};
use std::{
    collections::HashMap,
    path::Path,
    time::{Duration, Instant},
};
use voxel_assets::{Blocks, ContentRules};
use voxel_block::BlockId;
use voxel_chunk::{CellEdit, ChunkPos, LocalPos, SkyScan};
use voxel_core::{GameState, WorldSeed};
use voxel_world::{
    ChunkCoord, ChunkData, ChunkEdited, ChunkMap, ChunkPlanner, ChunkRevision,
    EditedChunks, GenTask, Generator, Retries, StreamingAnchor,
    StreamingConfig, StreamingStats, Unsaved, VoxelWorldPlugin,
};

/// The test has no players. Every committed revision must be explained by natural water.
#[derive(Default)]
struct Overflow {
    revision: ChunkRevision,
    edits: Vec<(LocalPos, CellEdit)>,
}

impl Overflow {
    /// Each jump visits fresh terrain. Replay writes against the seed and check the
    /// entire resulting chunk, including any decorations and its copy after eviction.
    fn verify(self, world: &World, pos: ChunkPos) {
        let registry = &world.resource::<Blocks>().0;
        let mut expected = world.resource::<Generator>().generate(pos);
        for (local, edit) in self.edits {
            // Removing an overlay alone or writing the same water level is not flow.
            let before = expected.apply_edit(local, edit);
            let after = expected.get(local);
            assert_ne!(before, after, "redundant write at {pos:?} {local:?}");
            let old = registry.state(before);
            assert!(
                !old.solid
                    && !registry.is_fluid_source(before)
                    && (registry.state(after).fluid.is_some()
                        || (after == BlockId::AIR && old.fluid.is_some())),
                "unexpected change at {pos:?} {local:?}: {before:?} -> {after:?}"
            );
        }
        let actual = world
            .resource::<ChunkMap>()
            .0
            .get(&pos)
            .and_then(|entity| world.get::<ChunkData>(*entity))
            .map(|data| &data.0)
            .or_else(|| world.resource::<EditedChunks>().0.get(&pos))
            .expect("simulated chunks must survive unloading");
        assert_eq!(actual.as_ref(), &expected, "unreported changes at {pos:?}");
    }
}

/// Repeatedly relocate independent views, then check every layer after the final move.
#[test]
#[ignore = "Wall-clock Release workload: 16 simultaneous anchors at 30 Hz"]
fn simultaneous_relocation() {
    const STEP: Duration = voxel_core::DayTime::TICK;
    const CAP: usize = 3 * SkyScan::LAYERS;
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, StatesPlugin, VoxelWorldPlugin))
        .insert_resource(TimeUpdateStrategy::ManualDuration(STEP))
        .insert_resource(
            StreamingConfig::builder()
                .radius(3)
                .unload_margin(1)
                .max_in_flight(CAP)
                .build(),
        )
        .insert_resource(WorldSeed(20_261_128));
    ContentRules::load_dir(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/content"),
    )
    .expect("shipping pack")
    .insert(app.world_mut());
    app.world_mut()
        .resource_mut::<NextState<GameState>>()
        .set(GameState::InGame);
    app.finish();
    app.cleanup();
    app.update();
    let world = app.world_mut();
    let anchors: Vec<_> = (0..16)
        .map(|i| {
            world
                .spawn((
                    StreamingAnchor,
                    Transform::from_xyz((i * 8192) as f32, 213., 0.),
                ))
                .id()
        })
        .collect();
    let mut running = world.query_filtered::<(), With<GenTask>>();
    // Overflow is a real edit. Record its history separately from generation failures
    // so an unexplained dirty flag still fails even if that chunk is evicted next frame.
    let mut failures = world.query_filtered::<&ChunkCoord, With<Retries>>();
    let mut dirty =
        world.query_filtered::<(&ChunkCoord, &ChunkRevision), With<Unsaved>>();
    let mut cursor = world
        .resource::<Messages<ChunkEdited>>()
        .get_cursor_current();
    let mut history = HashMap::<ChunkPos, Overflow>::new();
    let mut times = Vec::new();
    let start = Instant::now();
    let mut unloaded = 0;
    let mut jumps = 0;
    let mut max_jump = Duration::ZERO;
    loop {
        let shift = jumps < 32 && !times.is_empty() && times.len() % 4 == 0;
        if shift {
            for &entity in &anchors {
                app.world_mut()
                    .get_mut::<Transform>(entity)
                    .unwrap()
                    .translation += Vec3::new(4096., 0., 4096.);
            }
            jumps += 1;
        }
        let tick = Instant::now();
        app.update();
        let elapsed = tick.elapsed();
        if shift {
            max_jump = max_jump.max(elapsed);
        }
        times.push(elapsed);
        let world = app.world();
        let stats = world.resource::<StreamingStats>();
        let pending = running.iter(world).len();
        assert!(pending <= CAP);
        assert_eq!(
            failures.iter(world).next().map(|coord| coord.0),
            None,
            "generation retry"
        );
        for edit in cursor.read(world.resource::<Messages<ChunkEdited>>()) {
            let changes = history.entry(edit.pos).or_default();
            changes.revision.0 += 1;
            assert_eq!(
                edit.rev, changes.revision,
                "revision gap at {:?}",
                edit.pos
            );
            assert!(!edit.edits.is_empty());
            changes.edits.extend_from_slice(&edit.edits);
        }
        for (coord, revision) in dirty.iter(world) {
            assert_eq!(
                history.get(&coord.0).map(|changes| &changes.revision),
                Some(revision),
                "unpublished dirty chunk at {:?}",
                coord.0
            );
        }
        assert!(
            stats.unloaded - unloaded
                <= world.resource::<StreamingConfig>().unloads_per_frame as u64
        );
        unloaded = stats.unloaded;
        if jumps == 32 && pending == 0 && stats.queued == 0 {
            break;
        }
        assert!(
            start.elapsed() < Duration::from_secs(90),
            "streaming did not settle"
        );
        std::thread::sleep(STEP.saturating_sub(tick.elapsed()));
    }
    let world = app.world();
    let chunks = &world.resource::<ChunkMap>().0;
    let mut count = 0;
    for entity in anchors {
        let feet = world
            .get::<Transform>(entity)
            .unwrap()
            .translation
            .as_ivec3();
        for pos in ChunkPlanner::area(
            ChunkPos::from_world(feet).0,
            ChunkPlanner::data_radius(3),
        ) {
            assert!(
                chunks
                    .get(&pos)
                    .is_some_and(|e| world.get::<ChunkData>(*e).is_some()),
                "missing {pos:?}"
            );
            count += 1;
        }
    }
    assert_eq!(chunks.len(), count);
    // Regeneration must stay outside the timing window.
    let cache = &world.resource::<EditedChunks>().0;
    assert!(cache.keys().all(|pos| history.contains_key(pos)));
    for (pos, changes) in history {
        changes.verify(world, pos);
    }
    times.sort_unstable();
    let p99 = times
        .get((times.len() * 99).div_ceil(100) - 1)
        .expect("at least one streaming update");
    let missed = times.iter().filter(|&&t| t > STEP).count();
    eprintln!(
        "{} updates, {missed} over budget, p99={p99:?}, slowest move={max_jump:?}, {count} verified",
        times.len()
    );
}
