//! Natural water should flow through normal authoritative edits without a player interaction.
//! These seed coordinates are acceptance fixtures for TERRAIN_REVISION 14. Recheck the
//! sampled lips, banks and pools against generated terrain when the revision changes.
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use bevy::{prelude::*, state::app::StatesPlugin, time::TimeUpdateStrategy};
use voxel_assets::{Blocks, ContentRules};
use voxel_block::FluidLevel;
use voxel_chunk::{Chunk, ChunkPos};
use voxel_core::{GameState, WorldSeed};
use voxel_world::{
    ChunkData, ChunkEdited, ChunkMap, ChunkRevision, Edited, FluidTicks,
    Generator, Level, RemoteChunks, RemoteWorld, SaveWorld, StreamingAnchor,
    StreamingConfig, Unsaved, VoxelWorldPlugin, WorldSave,
};

/// Load real terrain with the clock stopped, then advance the same fixed ticks as the server.
struct River(App);

impl River {
    const SEED: i32 = 20_261_128;
    const LIP: IVec3 = IVec3::new(-3329, 144, -269);

    /// Bound the generation of the nine columns by updates while the clock is stopped.
    fn load(eye: IVec3, save: Option<&Path>) -> Self {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, StatesPlugin, VoxelWorldPlugin))
            .insert_resource(
                StreamingConfig::builder()
                    .radius(0)
                    .max_in_flight(128)
                    .build(),
            )
            .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::ZERO))
            .insert_resource(WorldSeed(Self::SEED));
        ContentRules::load_dir(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/content"),
        )
        .expect("load shipped world rules")
        .insert(app.world_mut());
        if let Some(dir) = save {
            let registry = Arc::clone(&app.world().resource::<Blocks>().0);
            let save = if dir.exists() {
                WorldSave::open(dir.to_owned(), registry)
            } else {
                let level = Level::builder()
                    .name("river".into())
                    .seed(Self::SEED)
                    .build();
                WorldSave::create(dir.to_owned(), &level, registry)
            };
            app.insert_resource(save.expect("create or reopen the test world"));
        }
        app.world_mut()
            .resource_mut::<NextState<GameState>>()
            .set(GameState::InGame);
        app.world_mut().spawn((
            StreamingAnchor,
            Transform::from_translation(eye.as_vec3()),
        ));
        let center = ChunkPos::from_world(eye).0;
        // Leave workers time to run without consuming a wall-clock budget on slow CI.
        let ready = (0..100_000).any(|_| {
            app.update();
            let map = &app.world().resource::<ChunkMap>().0;
            if center.neighbors().all(|(_, pos)| map.ready(pos.0.xz())) {
                return true;
            }
            std::thread::yield_now();
            false
        });
        assert!(ready, "river columns around {eye} failed to load");
        app.insert_resource(TimeUpdateStrategy::ManualDuration(
            FluidTicks::DELAY,
        ));
        Self(app)
    }

    /// Resolve an installed chunk so a missing sample can never pass for dry ground.
    fn chunk(&self, cell: IVec3) -> EntityRef<'_> {
        let world = self.0.world();
        let &entity = world
            .resource::<ChunkMap>()
            .0
            .get(&ChunkPos::from_world(cell).0)
            .expect("the sampled river column is loaded");
        world.entity(entity)
    }

    /// Install the same simulation plugin on a mirror to exercise its authority guard.
    fn mirror(&self) -> App {
        let source = self.0.world();
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, StatesPlugin, VoxelWorldPlugin))
            .insert_resource(RemoteWorld)
            .insert_resource(Blocks(Arc::clone(&source.resource::<Blocks>().0)))
            .insert_resource(Generator(Arc::clone(
                &source.resource::<Generator>().0,
            )))
            .insert_resource(TimeUpdateStrategy::ManualDuration(
                FluidTicks::DELAY,
            ));
        app.world_mut()
            .resource_mut::<NextState<GameState>>()
            .set(GameState::InGame);
        app.update();
        app
    }

    /// Inspect the current simulated water, including the individual falling states.
    fn water(&self, cell: IVec3) -> Option<FluidLevel> {
        let id = self
            .chunk(cell)
            .get::<ChunkData>()
            .expect("installed river data")
            .0
            .get(ChunkPos::from_world(cell).1);
        self.0.world().resource::<Blocks>().0.state(id).fluid
    }

    /// Wait only for the reach under test. Unloaded edges do not need to become active.
    fn settle(&mut self, cell: IVec3) {
        self.settle_within(cell, 12);
    }

    /// Wait until no tick is pending within `radius` blocks of the cell.
    fn settle_within(&mut self, cell: IVec3, radius: u32) {
        let settled = (0..100).any(|_| {
            self.0.update();
            !self
                .0
                .world()
                .resource::<FluidTicks>()
                .pending_near(cell, radius)
        });
        assert!(settled, "water near {cell} did not settle");
    }
}

/// The three-block drop crosses x=-3328. Its lip, falling states and pool must form one run.
#[test]
fn generated_river_spills_into_the_lower_reach() {
    let lip = River::LIP;
    let mut river = River::load(lip, None);
    assert_eq!(river.water(lip + IVec3::X), Some(FluidLevel::SOURCE));
    assert_eq!(river.water(lip), None);
    assert_eq!(river.water(lip - 3 * IVec3::Y), Some(FluidLevel::SOURCE));
    assert!(
        river
            .0
            .world()
            .resource::<FluidTicks>()
            .pending_near(lip, 1)
    );
    let pos = ChunkPos::from_world(lip).0;
    let baseline = Arc::clone(&river.chunk(lip).get::<ChunkData>().unwrap().0);
    let mut peer = river.mirror();
    RemoteChunks(peer.world_mut()).install_snapshot(
        pos,
        ChunkRevision(0),
        Arc::clone(&baseline),
    );
    // Let the client see the same dry lip and a full tick delay before any server edits.
    peer.update();
    assert!(!peer.world().resource::<FluidTicks>().pending_near(lip, 32));
    let mut cursor = river
        .0
        .world()
        .resource::<Messages<ChunkEdited>>()
        .get_cursor_current();
    let mut revision = 0;
    for _ in 0..32 {
        river.0.update();
        for message in cursor
            .read(river.0.world().resource::<Messages<ChunkEdited>>())
            .filter(|m| m.pos == pos)
        {
            let edits = message
                .edits
                .iter()
                .map(|(local, edit)| (local.index() as u16, *edit))
                .collect::<Vec<_>>();
            assert!(RemoteChunks(peer.world_mut()).apply_delta(
                pos,
                ChunkRevision(revision),
                message.rev,
                &edits
            ));
            revision = message.rev.0;
        }
    }
    for at in [lip, lip + IVec3::new(1, 0, 1)] {
        assert_eq!(river.water(at), Some(FluidLevel::flowing(7)));
        for depth in 1..=2 {
            assert_eq!(
                river.water(at - depth * IVec3::Y),
                Some(FluidLevel::FALLING)
            );
        }
        assert_eq!(river.water(at - 3 * IVec3::Y), Some(FluidLevel::SOURCE));
    }
    assert!(revision > 0);
    let entity = river.chunk(lip);
    assert!(entity.contains::<Edited>() && entity.contains::<Unsaved>());
    let remote = peer.world().resource::<ChunkMap>().0[&pos];
    assert_eq!(
        peer.world().get::<ChunkData>(remote).unwrap().0,
        entity.get::<ChunkData>().unwrap().0
    );
    // The immutable seeded snapshot remains reproducible after the simulation modifies its copy.
    assert_eq!(
        river.0.world().resource::<Generator>().generate(pos),
        *baseline
    );
}

/// Remove the private test world even if a checkpoint assertion fails.
struct SaveFolder(PathBuf);

impl SaveFolder {
    /// Allocate an independent name so concurrent checkpoint tests never share data.
    fn new() -> Self {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("test folder timestamp must follow the Unix epoch")
            .as_nanos();
        Self(
            std::env::temp_dir()
                .join(format!("voxel-river-{}-{nonce}", std::process::id())),
        )
    }
}

impl Drop for SaveFolder {
    /// Discard only this test's unique save directory.
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Reopening elsewhere should not spend the fixed-step budget on regenerable sources.
#[test]
fn clean_sources_wait_for_regeneration_after_reopening_elsewhere() {
    let folder = SaveFolder::new();
    let lip = River::LIP;
    let mut river = River::load(lip, Some(&folder.0));
    assert!(
        river
            .0
            .world()
            .resource::<FluidTicks>()
            .pending_near(lip, 1)
    );
    assert!(!river.chunk(lip + IVec3::X).contains::<Edited>());
    river.0.world_mut().trigger(SaveWorld { wait: true });
    river.0.world_mut().flush();
    drop(river);

    // The lake is far outside the river's streaming area. Nothing has ticked yet.
    let lake = River::load(IVec3::new(-1064, 198, 600), Some(&folder.0));
    assert!(!lake.0.world().resource::<FluidTicks>().pending_near(lip, 1));
    drop(lake);
    let mut river = River::load(lip, Some(&folder.0));
    river.settle(lip);
    assert_eq!(river.water(lip - 2 * IVec3::Y), Some(FluidLevel::FALLING));
}

/// Saving during a fall must resume it, and reopening the settled river must not edit it again.
#[test]
fn overflow_survives_a_mid_fall_checkpoint_without_reseeding_the_pool() {
    let lip = River::LIP;
    let folder = SaveFolder::new();
    let mut river = River::load(lip, Some(&folder.0));
    for _ in 0..2 {
        river.0.update();
    }
    assert_eq!(river.water(lip), Some(FluidLevel::flowing(7)));
    assert_eq!(river.water(lip - 2 * IVec3::Y), None);
    river.0.world_mut().trigger(SaveWorld { wait: true });
    river.0.world_mut().flush();
    drop(river);

    let mut river = River::load(lip, Some(&folder.0));
    assert_eq!(river.water(lip), Some(FluidLevel::flowing(7)));
    assert_eq!(river.water(lip - 2 * IVec3::Y), None);
    // The snapshot covers the whole chunk, and this reach spreads up to 28 blocks
    // west of the lip, so wait for every cell of the chunk to settle.
    river.settle_within(lip, Chunk::SIZE.unsigned_abs());
    assert_eq!(river.water(lip - 2 * IVec3::Y), Some(FluidLevel::FALLING));
    let snapshot: Arc<Chunk> =
        Arc::clone(&river.chunk(lip).get::<ChunkData>().unwrap().0);
    river.0.world_mut().trigger(SaveWorld { wait: true });
    river.0.world_mut().flush();
    drop(river);

    let mut river = River::load(lip, Some(&folder.0));
    river.settle(lip);
    let entity = river.chunk(lip);
    assert_eq!(entity.get::<ChunkData>().unwrap().0, snapshot);
    assert_eq!(entity.get::<ChunkRevision>(), Some(&ChunkRevision(0)));
    assert!(!entity.contains::<Unsaved>());
}

/// The 12-block lake outlet falls over three ledges and through the y=192 seam.
#[test]
fn lake_outlet_cascades_to_the_river_without_an_air_gap() {
    let lake = IVec3::new(-434, 202, 2014);
    let pool = IVec3::new(-437, 190, 2015);
    let mut river = River::load(lake, None);
    assert_eq!(river.water(lake), Some(FluidLevel::SOURCE));
    assert_eq!(river.water(pool), Some(FluidLevel::SOURCE));
    // Neighboring sources refill this supported sill only after streaming.
    assert_eq!(river.water(lake - IVec3::X), None);
    // Each lip and the bottom of its fall. The next lip starts where the previous fall lands,
    // and the last fall turns south onto the pool.
    let falls = [
        (IVec3::new(-436, 202, 2014), 200),
        (IVec3::new(-437, 200, 2014), 196),
        (IVec3::new(-437, 196, 2015), 191),
    ];
    for (lip, _) in falls {
        assert_eq!(river.water(lip), None);
    }

    river.settle(lake.with_y(196));
    assert_eq!(river.water(lake - IVec3::X), Some(FluidLevel::SOURCE));
    for (lip, bottom) in falls {
        assert_eq!(river.water(lip), Some(FluidLevel::flowing(7)));
        for y in bottom..lip.y {
            assert_eq!(
                river.water(lip.with_y(y)),
                Some(FluidLevel::FALLING),
                "{lip}, {y}"
            );
        }
    }
    assert_eq!(river.water(pool), Some(FluidLevel::SOURCE));
}

/// A steep bend drains over its downstream ledge while its diagonal outer bank retains the river.
#[test]
fn stepped_bend_does_not_flood_the_outer_slope() {
    let lip = IVec3::new(2031, 147, 1445);
    let mut river = River::load(lip, None);
    assert_eq!(river.water(lip + IVec3::Z), Some(FluidLevel::SOURCE));
    assert_eq!(river.water(lip), None);
    river.settle(lip);
    for y in 144..=147 {
        assert!(river.water(lip.with_y(y)).is_some(), "gap at y={y}");
    }
    // The dry outer bank east of the lip sits level with the spill and must stay dry.
    let generator = river.0.world().resource::<Generator>();
    for x in 2035..=2036 {
        let bank = generator.surface_at(x, lip.z);
        assert!(bank.water.is_none());
        assert_eq!(bank.ground + 1, lip.y);
        assert_eq!(river.water(IVec3::new(x, bank.ground + 1, lip.z)), None);
    }
}

/// Open sky alone cannot start a tick or create a save record in a lake or deep ocean.
#[test]
fn still_water_stays_unmodified_when_its_neighbors_stream_in() {
    for eye in [IVec3::new(-1064, 198, 600), IVec3::new(-1552, 128, -4656)] {
        let mut river = River::load(eye, None);
        assert_eq!(river.water(eye), Some(FluidLevel::SOURCE));
        for _ in 0..8 {
            assert!(
                !river
                    .0
                    .world()
                    .resource::<FluidTicks>()
                    .pending_near(eye, 16)
            );
            river.0.update();
        }
        let entity = river.chunk(eye);
        assert_eq!(entity.get::<ChunkRevision>(), Some(&ChunkRevision(0)));
        assert!(!entity.contains::<Edited>() && !entity.contains::<Unsaved>());
    }
}
