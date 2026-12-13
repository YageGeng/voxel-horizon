//! Release stress test for end-to-end streaming. Run separately from timing-sensitive suites.
use bevy::{prelude::*, state::app::StatesPlugin, time::TimeUpdateStrategy};
use std::{
    path::Path,
    time::{Duration, Instant},
};
use voxel_assets::ContentRules;
use voxel_chunk::{ChunkPos, SkyScan};
use voxel_state::{GameState, WorldSeed};
use voxel_world::{
    ChunkData, ChunkMap, ChunkPlanner, GenTask, Retries, StreamingAnchor,
    StreamingConfig, StreamingStats, Unsaved, VoxelWorldPlugin,
};

/// Repeatedly relocate independent views, then check every layer after the final move.
#[test]
#[ignore = "Wall-clock Release workload: 16 simultaneous anchors at 64 Hz"]
fn simultaneous_relocation() {
    const STEP: Duration = Duration::from_micros(15625);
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
    let mut failures =
        world.query_filtered::<(), Or<(With<Retries>, With<Unsaved>)>>();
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
        assert_eq!(failures.iter(world).len(), 0);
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
