//! Operator metrics must follow the simulation clock and actual publication boundaries.

use super::*;
use bevy::time::TimeUpdateStrategy;
use std::sync::Arc;
use voxel_core::DayTime;
use voxel_server::metrics::{Phase, ServerTickMetrics};
use voxel_world::{Level, SaveWorld, WorldSave};

/// The first automatic frame can also be the last one, with no later delta to charge its work to.
#[test]
fn automatic_shutdown_window_covers_the_last_update() {
    let (host, _client) = local_pair(16);
    let mut app = config()
        .into_app(
            fixture_rules(),
            ServerTransport::Integrated(ServerMux::new(host)),
        )
        .unwrap();
    let delay = Duration::from_millis(25);
    app.add_systems(Last, move || std::thread::sleep(delay));
    app.world_mut().write_message(AppExit::Success);
    app.update();
    let metrics = app.world().resource::<ServerTickMetrics>();
    let shutdown = metrics.last_report().expect("exit closes the window");
    assert!(shutdown[Phase::Update].max >= delay);
    assert!(
        shutdown.elapsed >= shutdown[Phase::Update].max,
        "{shutdown:?}"
    );
}

/// Include the outer fixed schedules too, even when a different system is already running there.
#[test]
fn slow_outer_fixed_schedules_charge_one_step() {
    let (host, _client) = local_pair(16);
    let mut app = config()
        .into_app(
            fixture_rules(),
            ServerTransport::Integrated(ServerMux::new(host)),
        )
        .unwrap();
    let work = || std::thread::sleep(Duration::from_millis(20));
    app.add_systems(FixedFirst, work)
        .add_systems(FixedLast, work)
        .insert_resource(TimeUpdateStrategy::ManualDuration(DayTime::TICK));
    app.update();
    app.update();
    let report = app.world().resource::<ServerTickMetrics>().snapshot();
    assert_eq!(report[Phase::Fixed].count, 1);
    assert!(report[Phase::Fixed].mean >= Duration::from_millis(40));
    assert_eq!(report.over_budget, 1);
}

/// A paused update, a three-step catch-up and a reporting boundary are three different events.
#[test]
fn reporting_windows_distinguish_steps_from_updates() {
    let (host, _client) = local_pair(16);
    let mut app = config()
        .into_app(
            fixture_rules(),
            ServerTransport::Integrated(ServerMux::new(host)),
        )
        .unwrap();
    app.insert_resource(TimeUpdateStrategy::ManualDuration(Duration::ZERO));
    app.update();
    let start = app.world().resource::<ServerTickMetrics>().snapshot();
    assert_eq!(start[Phase::Fixed].count, 0);
    assert_eq!(start[Phase::Sessions].count, 1);
    app.insert_resource(TimeUpdateStrategy::ManualDuration(3 * DayTime::TICK));
    app.update();
    let frame = app.world().resource::<ServerTickMetrics>().snapshot();
    for phase in [
        Phase::Fixed,
        Phase::Simulation,
        Phase::Players,
        Phase::Wildlife,
        Phase::Post,
    ] {
        assert_eq!(frame[phase].count, 3, "{phase:?}");
        assert!(frame[phase].max > Duration::ZERO, "{phase:?}");
    }
    for phase in [
        Phase::Update,
        Phase::Sessions,
        Phase::Streaming,
        Phase::Columns,
    ] {
        assert_eq!(frame[phase].count, 2, "{phase:?}");
    }
    assert_eq!(frame.catch_up, 2);
    assert_eq!(frame.overloads, 0);

    // Pausing virtual time must not stall the operator's wall-time window.
    app.world_mut().resource_mut::<Time<Virtual>>().pause();
    app.insert_resource(TimeUpdateStrategy::ManualDuration(
        ServerTickMetrics::INTERVAL,
    ));
    app.update();
    let metrics = app.world().resource::<ServerTickMetrics>();
    let last = metrics.last_report().unwrap();
    // Manual advances remain exact even when paused or doing real work between frames.
    assert_eq!(
        last.elapsed,
        ServerTickMetrics::INTERVAL + 3 * DayTime::TICK
    );
    assert_eq!(last[Phase::Update].count, 3);
    assert_eq!(last[Phase::Fixed].count, 3);
    assert_eq!(last.catch_up, 2);
    assert_eq!(metrics.snapshot()[Phase::Fixed].count, 0);
    app.world_mut().resource_mut::<Time<Virtual>>().unpause();
    app.insert_resource(TimeUpdateStrategy::ManualDuration(DayTime::TICK));
    app.update();
    let next = app.world().resource::<ServerTickMetrics>().snapshot();
    assert_eq!(next[Phase::Fixed].count, 1);
    assert_eq!(next[Phase::Update].count, 1);
    assert_eq!(next.catch_up, 0);
    assert_eq!(next.elapsed, DayTime::TICK);
}

/// The integrated path shares columns and keeps reliable messages pending on a one-slot link.
#[test]
fn local_pressure_is_visible_without_inventing_compression() {
    let rules = fixture_rules();
    let (host, io) = local_pair(1);
    let mut client = Client::hello(io, "local", digest(&rules));
    let mut app = config()
        .into_app(rules, ServerTransport::Integrated(ServerMux::new(host)))
        .unwrap();
    app.insert_resource(TimeUpdateStrategy::ManualDuration(Duration::ZERO));
    for _ in 0..4 {
        app.update();
    }
    let held = app.world().resource::<ServerTickMetrics>().snapshot();
    assert!(held.network.queued > 0);
    assert!(held.network.full > 0);
    assert!(held.network.backlog_peak > 0);
    client.take(
        || app.update(),
        |e| matches!(e, ClientEvent::SharedColumn { .. }),
    );
    let sent = app.world().resource::<ServerTickMetrics>().snapshot();
    assert!(sent.columns.shared > 0);
    assert_eq!(sent.columns.requests, sent.columns.shared);
    assert_eq!(sent.columns.encoded_bytes, 0);
    assert_eq!(sent.encoding.completed, 0);
    // Local interest can wait for generation or a queue slot, but never needs an encoder.
    assert_eq!(sent.encoding.queued_peak, 0);
    assert_eq!(sent.encoding.in_flight_peak, 0);
    assert!(sent.generation.completed > 0);
    assert!(sent.generation.wait > Duration::ZERO);
    assert!(sent.generation.run > Duration::ZERO);
    assert!(sent.generation.in_flight_peak > 0);
    assert_eq!(sent[Phase::Fixed].count, 0);
}

/// A repair can reuse a version only until a transaction changes any layer in its stack.
#[test]
fn resync_distinguishes_layer_revisions_at_the_same_coordinate() {
    let rules = fixture_rules();
    let stone = rules
        .blocks
        .0
        .default_state(rules.blocks.0.block_by_name("stone").unwrap());
    let (host, io) = local_pair(512);
    let mut client = Client::hello(io, "repair", digest(&rules));
    let mut app = config()
        .into_app(rules, ServerTransport::Integrated(ServerMux::new(host)))
        .unwrap();
    app.insert_resource(TimeUpdateStrategy::ManualDuration(Duration::ZERO));
    let ClientEvent::SharedColumn { epoch, column } = client.take(
        || app.update(),
        |e| matches!(e, ClientEvent::SharedColumn { .. }),
    ) else {
        unreachable!()
    };
    let [x, z] = column.key;
    let pos = ChunkPos(IVec3::new(x, 7, z));
    for edit in [false, true] {
        if edit {
            app.world_mut()
                .run_system_once(move |mut terrain: VoxelWorld<'_, '_>| {
                    terrain
                        .set_block(pos.origin() + IVec3::splat(2), stone)
                        .expect("edit loaded layer");
                })
                .unwrap();
        }
        client
            .io
            .send_control(ControlC2S::RequestChunkResync {
                epoch,
                pos: pos.0.to_array(),
            })
            .unwrap();
        client.take(|| app.update(), |e| baseline_at(e, pos).is_some());
        // Other bootstrap columns may arrive at any time, but none of those are duplicates.
        let c = app
            .world()
            .resource::<ServerTickMetrics>()
            .snapshot()
            .columns;
        assert_eq!(c.requests - c.distinct as u64, 1, "edit={edit}");
    }
}

impl authority::RecoveryFolder {
    /// Keep both failure scenarios on an isolated writer with a stopped reporting clock.
    fn checkpoint_server(&self) -> (App, LocalClient) {
        let rules = fixture_rules();
        let mut settings = config();
        settings.save = Some(
            WorldSave::create(
                self.0.clone(),
                &Level::builder().name("metrics".into()).seed(42).build(),
                Arc::clone(&rules.blocks.0),
            )
            .expect("create the isolated checkpoint world"),
        );
        let (host, client) = local_pair(16);
        let mut app = settings
            .into_app(rules, ServerTransport::Integrated(ServerMux::new(host)))
            .expect("start the checkpoint writer");
        app.insert_resource(TimeUpdateStrategy::ManualDuration(Duration::ZERO));
        app.update();
        (app, client)
    }
}

/// A failed region write blocks the server but cannot replace the last published generation.
#[test]
fn failed_chunk_barrier_counts_once_and_preserves_the_checkpoint() {
    use voxel_block::BlockId;
    use voxel_chunk::Chunk;
    use voxel_world::{ChunkCoord, ChunkData, Unsaved};

    let folder = authority::RecoveryFolder(
        std::env::temp_dir()
            .join(format!("vh-tick-region-{}", std::process::id())),
    );
    let (mut app, _client) = folder.checkpoint_server();
    let save = |app: &mut App| {
        app.world_mut().trigger(SaveWorld { wait: true });
        app.world_mut().flush();
        app.update();
        app.world().resource::<ServerTickMetrics>().snapshot()
    };
    let first = save(&mut app);
    assert_eq!(first[Phase::Save].count, 1);
    assert!(first.checkpoint.is_some());
    let manifest = folder.0.join("checkpoint.json");
    let published = std::fs::read(&manifest).unwrap();
    // Block the actual temporary file while leaving the committed region directory intact.
    let dirty = app
        .world_mut()
        .spawn((
            ChunkCoord(ChunkPos::default()),
            ChunkData(Arc::new(Chunk::Uniform(BlockId::AIR))),
            Unsaved,
        ))
        .id();
    let obstruction = folder.0.join("checkpoints/working/0.0.0.region.tmp");
    std::fs::create_dir(&obstruction).unwrap();
    let failed = save(&mut app);
    assert!(app.world().get::<Unsaved>(dirty).is_some());
    assert_eq!(std::fs::read(&manifest).unwrap(), published);
    assert_eq!(failed.checkpoint, first.checkpoint);
    assert_eq!(failed[Phase::Save].count, 2);
    assert!(failed[Phase::Save].p50 > Duration::ZERO);

    std::fs::remove_dir(&obstruction).unwrap();
    let retry = save(&mut app);
    assert_eq!(retry[Phase::Save].count, 3);
    assert!(app.world().get::<Unsaved>(dirty).is_none());
    assert_ne!(std::fs::read(&manifest).unwrap(), published);
}

/// A rejected manifest and a pending worker must never overwrite the last successful sample.
#[test]
fn checkpoint_timing_follows_publication_and_survives_rollover() {
    let folder = authority::RecoveryFolder(
        std::env::temp_dir()
            .join(format!("vh-tick-checkpoint-{}", std::process::id())),
    );
    let (mut app, _client) = folder.checkpoint_server();
    let checkpoint = |app: &App| {
        app.world()
            .resource::<ServerTickMetrics>()
            .snapshot()
            .checkpoint
    };
    let save = |app: &mut App, wait| {
        app.world_mut().trigger(SaveWorld { wait });
        app.world_mut().flush();
        app.update();
    };
    assert!(checkpoint(&app).is_none());
    // Deferred commands may be applied much later by an embedding app. Only the two
    // active sections belong to the simulation's blocked time.
    let start = Instant::now();
    app.world_mut().trigger(SaveWorld { wait: true });
    let chunks = start.elapsed();
    std::thread::sleep(Duration::from_millis(25));
    let start = Instant::now();
    app.world_mut().flush();
    let active = chunks + start.elapsed();
    app.update();
    let first = checkpoint(&app).unwrap();
    assert!(first.blocked > Duration::ZERO);
    assert!(first.blocked <= active, "{first:?} exceeded {active:?}");
    assert!(!first.background);
    let obstruction = folder.0.join("checkpoint.json.tmp");
    std::fs::create_dir(&obstruction).unwrap();
    save(&mut app, false);
    save(&mut app, true);
    assert_eq!(checkpoint(&app), Some(first));
    std::fs::remove_dir(&obstruction).unwrap();
    save(&mut app, false);
    let deadline = Instant::now() + Duration::from_secs(5);
    while checkpoint(&app) == Some(first) {
        assert!(Instant::now() < deadline, "background save not collected");
        app.update();
        std::thread::yield_now();
    }
    let latest = checkpoint(&app).unwrap();
    assert!(latest.background && latest.blocked > Duration::ZERO);
    assert!(latest.finished >= first.finished);
    app.insert_resource(TimeUpdateStrategy::ManualDuration(
        ServerTickMetrics::INTERVAL,
    ));
    app.update();
    assert_eq!(checkpoint(&app), Some(latest));
    // The exit observer must publish before the last short window is logged.
    app.insert_resource(TimeUpdateStrategy::ManualDuration(Duration::ZERO));
    app.world_mut().write_message(AppExit::Success);
    app.update();
    let metrics = app.world().resource::<ServerTickMetrics>();
    let shutdown = metrics.last_report().unwrap();
    assert_eq!(shutdown[Phase::Save].count, 1);
    assert!(!shutdown.checkpoint.unwrap().background);
}

/// A failed chunk barrier must override SIGINT's usual 130 even if a background save just succeeded.
#[test]
fn interrupted_exit_reports_a_failed_final_chunk_barrier() {
    use voxel_block::BlockId;
    use voxel_chunk::Chunk;
    use voxel_world::{ChunkCoord, ChunkData, Unsaved};

    let folder =
        authority::RecoveryFolder::private("failed-interrupted-shutdown");
    let (mut app, _client) = folder.checkpoint_server();
    app.world_mut().trigger(SaveWorld { wait: false });
    app.world_mut().flush();
    // Wait for the worker's rename without collecting its result. The obstruction
    // must affect only the exit write now that publication rejects subdirectories.
    let manifest = folder.0.join("checkpoint.json");
    let deadline = Instant::now() + Duration::from_secs(5);
    while !manifest.try_exists().unwrap() {
        assert!(Instant::now() < deadline, "background save not published");
        std::thread::yield_now();
    }
    let dirty = app
        .world_mut()
        .spawn((
            ChunkCoord(ChunkPos::default()),
            ChunkData(Arc::new(Chunk::Uniform(BlockId::AIR))),
            Unsaved,
        ))
        .id();
    std::fs::create_dir(folder.0.join("checkpoints/working/0.0.0.region.tmp"))
        .unwrap();
    app.world_mut().write_message(AppExit::from_code(130));
    app.update();
    let save = app.world().resource::<WorldSave>();
    assert_eq!(save.checkpoint_generation(), Some(1));
    assert!(save.last_checkpoint().unwrap().background);
    assert!(app.world().get::<Unsaved>(dirty).is_some());
    assert_eq!(app.should_exit(), Some(AppExit::error()));
}

/// Losing access to the root directory must neither acknowledge shutdown nor reclaim g1.
#[cfg(unix)]
#[test]
fn interrupted_exit_reports_root_sync_failure_and_retains_the_previous_generation()
 {
    use std::{fs, os::unix::fs::PermissionsExt};
    use voxel_block::BlockId;
    use voxel_chunk::Chunk;
    use voxel_world::{ChunkCoord, ChunkData, ExitCheckpoint, Unsaved};

    let folder = authority::RecoveryFolder::private("f3-exit-root-sync");
    let (mut app, _client) = folder.checkpoint_server();
    let dirty = app
        .world_mut()
        .spawn((
            ChunkCoord(ChunkPos::default()),
            ChunkData(Arc::new(Chunk::Uniform(BlockId::AIR))),
            Unsaved,
        ))
        .id();
    app.world_mut().trigger(SaveWorld { wait: true });
    app.world_mut().flush();
    let timing = app.world().resource::<WorldSave>().last_checkpoint();
    let before = folder.file_tree().unwrap();
    app.world_mut().entity_mut(dirty).insert(Unsaved);

    // Mode 0300 allows renames but denies opening the directory for fsync.
    let mode = fs::metadata(&folder.0).unwrap().permissions();
    fs::set_permissions(&folder.0, fs::Permissions::from_mode(0o300)).unwrap();
    if fs::File::open(&folder.0).is_ok() {
        // A privileged process can bypass the fixture's permission fault.
        fs::set_permissions(&folder.0, mode).unwrap();
        return;
    }
    app.world_mut().write_message(AppExit::from_code(130));
    app.update();
    fs::set_permissions(&folder.0, mode).unwrap();
    // A denied root open is known before the rename, so the whole tree must match.
    assert_eq!(folder.file_tree().unwrap(), before);
    assert_eq!(app.should_exit(), Some(AppExit::error()));
    let result = app.world().resource::<ExitCheckpoint>().0.as_ref().unwrap();
    let error = result
        .as_ref()
        .expect_err("durability was not confirmed")
        .to_string();
    assert!(error.contains("sync") && error.contains("g2"), "{error}");
    assert_eq!(
        app.world().resource::<WorldSave>().last_checkpoint(),
        timing
    );
    assert!(app.world().get::<Unsaved>(dirty).is_some());
    // The same writer must remain retryable without ever deleting a visible generation.
    app.world_mut().trigger(SaveWorld { wait: true });
    app.world_mut().flush();
    let result = app.world().resource::<ExitCheckpoint>().0.as_ref().unwrap();
    let generation = *result.as_ref().expect("sync retry");
    assert_eq!(generation, 2);
    assert!(app.world().get::<Unsaved>(dirty).is_none());
    assert_eq!(
        WorldSave::open(folder.0.clone(), fixture_rules().blocks.0)
            .unwrap()
            .checkpoint_generation(),
        Some(generation)
    );
}
