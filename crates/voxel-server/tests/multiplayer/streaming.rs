//! Terrain publication under sustained edits and independently negotiated player views.
use super::*;
use voxel_world::{
    ChunkMap, ChunkPlanner, Generator, StreamingAnchor, StreamingStats,
};

/// A busy spawn column must become visible while edits continue, then reach the final revision.
#[test]
fn continuous_edits_do_not_starve_the_initial_column() {
    let rules = ContentRules::load_dir(&content()).expect("shipped pack");
    let fingerprint = digest(&rules);
    let blocks = std::sync::Arc::clone(&rules.blocks.0);
    let [stone, glass] = ["stone", "glass"].map(|name| {
        blocks.default_state(blocks.block_by_name(name).expect("material"))
    });
    let server = QuicServer::bind(loopback()).expect("listener");
    let addr = server.local_addr();
    let mut settings = config();
    settings.seed = 20261128;
    let mut app = settings
        .into_app(rules, ServerTransport::Dedicated(server))
        .expect("server");
    app.update();
    let spawn = app.world().resource::<Generator>().spawn_cell(&blocks);
    let cell = spawn + IVec3::Y * 96;
    let (pos, local) = ChunkPos::from_world(cell);
    let key = pos.0.xz();
    app.world_mut().spawn((
        StreamingAnchor,
        Transform::from_translation(spawn.as_vec3()),
    ));
    let deadline = Instant::now() + Duration::from_secs(12);
    while !app.world().resource::<ChunkMap>().0.ready(key) {
        assert!(Instant::now() < deadline);
        app.update();
        std::thread::yield_now();
    }
    let mut peer = Client::hello(
        QuicClient::connect(addr).expect("connect"),
        "builder",
        fingerprint,
    );
    let mut edits = 0;
    let mut first = None;
    let mut latest = None;
    // The peer may receive independent streams out of order. Check publication by revision.
    for tick in 0..160 {
        if tick < 128 {
            let id = if tick % 2 == 0 { stone } else { glass };
            let old = app
                .world_mut()
                .run_system_once(move |mut world: VoxelWorld<'_, '_>| {
                    world.set_block(cell, id)
                })
                .expect("edit system")
                .expect("loaded cell");
            assert_ne!(id, old);
            edits += 1;
        }
        app.update();
        std::thread::sleep(Duration::from_millis(3));
        peer.io.poll_events(&mut peer.inbox);
        for event in peer.inbox.drain(..) {
            if let Some((_, rev, chunk)) = baseline_at(&event, pos) {
                first.get_or_insert(tick);
                if chunk.get(local) == glass {
                    latest = Some(latest.unwrap_or(0).max(rev));
                }
            }
            if let ClientEvent::Stream(StreamS2C::ChunkDelta(delta)) = event
                && delta.pos == pos.0.to_array()
                && delta.edits.contains(&(
                    local.index() as u16,
                    voxel_chunk::CellEdit::Set(glass),
                ))
            {
                latest = Some(latest.unwrap_or(0).max(delta.new_rev));
            }
        }
    }
    assert!(
        first.is_some_and(|t| t < 128),
        "baseline arrived on tick {first:?}"
    );
    assert_eq!(latest, Some(edits));
}

/// A low-distance peer on a large server only needs its own disk and the lighting halo.
#[test]
fn generation_respects_the_smaller_negotiated_view() {
    let rules = fixture_rules();
    let fingerprint = digest(&rules);
    let (server, mut client) = local_pair(256);
    let mut settings = config();
    settings.view_radius = 16;
    let mut app = settings
        .into_app(rules, ServerTransport::Integrated(ServerMux::new(server)))
        .expect("server");
    client
        .send_control(ControlC2S::Hello {
            content_digest: fingerprint,
            player_id: PlayerId::new("near").unwrap(),
            display_name: "near".into(),
            view_radius: 4,
        })
        .unwrap();
    app.update();
    let world = app.world();
    let assigned = world.resource::<ChunkMap>().0.len()
        + world.resource::<StreamingStats>().queued;
    assert_eq!(
        assigned,
        ChunkPlanner::area(ChunkPos::default(), ChunkPlanner::data_radius(4))
            .count()
    );
}
