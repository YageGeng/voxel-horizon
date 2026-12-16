//! Exercise the spatial survey, replicated columns and real headless voice lifecycle.

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use bevy::prelude::*;
use voxel_assets::{Blocks, SoundBank};
use voxel_audio::{SoundMix, VoiceLowPass, VoiceVolume};
use voxel_block::{BlockId, FluidLevel};
use voxel_chunk::{Biome, BiomeTile, CellEdit, Chunk, ChunkPos};
use voxel_core::GameState;
use voxel_game::WaterAudioPlugin;
use voxel_mesh::{WaterFlow, WaterImpact};
use voxel_render::{CameraEnvironment, WeatherFrame};
use voxel_scene::{WaterFlows, WaterImpacts};
use voxel_world::{ChunkMap, ChunkRevision, RemoteChunks, RemoteWorld};

use super::audio_client;

// Four targets can overlap with two outgoing loops during a crossfade.
const TARGETS: usize = 4;
const MAX_LIVE: usize = 6;

/// Drive one survey and one full fade, then read the mixer's real, spatialized voices.
fn settled(world: &mut World) -> Vec<(Vec3, f32, VoiceLowPass)> {
    world
        .resource_mut::<Time<Virtual>>()
        .advance_by(Duration::from_secs(5));
    // The first pass starts arrivals at zero. The second brings them to their target gain.
    for _ in 0..2 {
        world.run_schedule(PostUpdate);
    }
    world
        .query::<(&Transform, &VoiceVolume, &VoiceLowPass)>()
        .iter(world)
        .map(|(transform, volume, filter)| {
            (transform.translation, volume.0, *filter)
        })
        .collect()
}

/// Install accepted mesh samples at the corresponding chunk positions, including signed seams.
fn flows(world: &mut World, samples: impl IntoIterator<Item = WaterFlow>) {
    let mut chunks =
        std::collections::HashMap::<ChunkPos, Vec<WaterFlow>>::new();
    for flow in samples {
        chunks
            .entry(ChunkPos::from_world(flow.cell).0)
            .or_default()
            .push(flow);
    }
    for (pos, samples) in chunks {
        let entity = world.spawn(WaterFlows::from(samples)).id();
        world.resource_mut::<ChunkMap>().0.insert(pos, entity);
    }
}

/// Remove a single packed clip to distinguish layers that share the same position.
fn disable(world: &mut World, event: &str) {
    let clip = world
        .resource::<SoundBank>()
        .select(&event.parse().expect("valid event ID"))
        .expect("bundled water event")
        .clip
        .handle()
        .id();
    assert!(
        world
            .resource_mut::<Assets<AudioSource>>()
            .remove(clip)
            .is_some()
    );
}

/// A flat, isolated source and a river can share a water level. Only
/// connected samples from an actual river biome receive the quiet bed.
#[test]
fn level_sources_need_river_metadata_and_real_water() {
    let (mut app, _) = audio_client(WaterAudioPlugin, false);
    let world = app.world_mut();
    disable(world, "horizon:ambient.waterfall");
    flows(
        world,
        [WaterFlow {
            cell: IVec3::ZERO,
            level: FluidLevel::SOURCE,
            slope: 0.,
        }],
    );
    assert!(settled(world).is_empty());
    for biome in [
        Biome::Lake,
        Biome::DeepOcean,
        Biome::Plains,
        Biome::RiverValley,
    ] {
        // The mirror accepts biome metadata only once per subscription.
        let mut chunks = world.resource_mut::<ChunkMap>();
        let entity = chunks.0.remove(&ChunkPos::default()).unwrap();
        chunks.0.insert(ChunkPos::default(), entity);
        chunks.0.set_biomes(
            IVec2::ZERO,
            Arc::new(BiomeTile {
                cells: [biome; BiomeTile::CELLS],
            }),
        );
        assert_eq!(
            settled(world).len(),
            if biome == Biome::RiverValley { 2 } else { 0 }
        );
    }
    world
        .resource_mut::<ChunkMap>()
        .0
        .remove(&ChunkPos::default());
    assert!(settled(world).is_empty());
}

/// Depth and speed both drive the rushing layer; a curtain without a foot
/// remains audible and does not fabricate a heavy impact.
#[test]
fn depth_slope_and_distance_shape_runoff() {
    let (mut app, _) = audio_client(WaterAudioPlugin, false);
    let world = app.world_mut();
    // Only the rushing layer should remain. A fabricated waterfall would add a second voice.
    disable(world, "horizon:ambient.stream");
    let mut rush = |level, slope, x: i32| {
        // A 2x2x2 curtain is still above the mixer threshold at 24 blocks.
        // Keep the shallow and deep runoff comparisons on a single surface cell.
        let cells = if level == FluidLevel::FALLING { 8 } else { 1 };
        flows(
            world,
            (0..cells).map(|i| WaterFlow {
                cell: IVec3::new(
                    (x - 1).max(0) + (i & 1),
                    (i >> 1) & 1,
                    i >> 2,
                ),
                level,
                slope,
            }),
        );
        let voices = settled(world);
        if x == 30 {
            assert!(voices.is_empty());
            return 0.;
        }
        assert_eq!(voices.len(), 1);
        voices[0].1
    };
    let shallow = rush(FluidLevel::flowing(1), 0.06, 0);
    let deep = rush(FluidLevel::flowing(7), 0.06, 0);
    let steep = rush(FluidLevel::flowing(7), 0.45, 0);
    assert!(shallow > 0. && shallow < deep && deep < steep);
    let mut last = rush(FluidLevel::FALLING, 1., 0);
    for distance in [3, 12, 24, 30] {
        let gain = rush(FluidLevel::FALLING, 1., distance);
        assert!(gain < last);
        last = gain;
    }
    assert_eq!(last, 0.);
}

/// Adjacent cells across zero share a stable centroid. Reordering equally
/// strong distant clusters does not change which ones fit into the budget.
#[test]
fn clusters_are_stable_across_chunk_seams_and_limited_by_audibility() {
    let mut points = vec![IVec3::NEG_X, IVec3::ZERO];
    points.extend(
        [IVec3::X, IVec3::NEG_X, IVec3::Z, IVec3::NEG_Z, IVec3::Y]
            .map(|v| v * 8),
    );
    let rank = |points: &[IVec3]| {
        let (mut app, _) = audio_client(WaterAudioPlugin, false);
        let world = app.world_mut();
        flows(
            world,
            points.iter().map(|&cell| WaterFlow {
                cell,
                level: FluidLevel::FALLING,
                slope: 1.,
            }),
        );
        let mut voices = settled(world);
        voices.sort_by(|a, b| {
            b.1.total_cmp(&a.1).then_with(|| {
                a.0.to_array().partial_cmp(&b.0.to_array()).unwrap()
            })
        });
        assert_eq!(voices.len(), TARGETS);
        assert_eq!(voices[0].0.x, 0.);
        assert!(voices[0].1 > voices[1].1);
        voices
    };
    let normal = rank(&points);
    points.reverse();
    assert_eq!(normal, rank(&points));
}

/// A wide cascade should keep the river and brook audible even when
/// every impact point would outrank them on level alone.
#[test]
fn landings_share_the_budget_with_surface_flow() {
    let (mut app, _) = audio_client(WaterAudioPlugin, false);
    let world = app.world_mut();
    let blocks = &world.resource::<Blocks>().0;
    let pool = blocks.default_state(blocks.block_by_name("water").unwrap());
    let falling = blocks.with_property(pool, "level", "8").unwrap();
    let mut chunk = Chunk::Uniform(BlockId::AIR);
    let impacts = [0, 8, 16, 24].map(|x| {
        let cell = IVec3::X * x;
        for y in 0..12 {
            chunk.set(ChunkPos::from_world(cell + IVec3::Y * y).1, falling);
        }
        WaterImpact {
            cell,
            offset: Vec3::ZERO,
            light: default(),
        }
    });
    RemoteChunks(world).install_snapshot(
        ChunkPos::default(),
        ChunkRevision(1),
        Arc::new(chunk),
    );
    let entity = world.resource::<ChunkMap>().0[&ChunkPos::default()];
    world.entity_mut(entity).insert((
        WaterImpacts(impacts.to_vec()),
        WaterFlows::from(vec![WaterFlow {
            cell: IVec3::X,
            level: FluidLevel::flowing(5),
            slope: 0.1,
        }]),
    ));
    let voices = settled(world);
    assert_eq!(voices.len(), TARGETS);
    // The two nearest falls win, leaving both stream and river voices over the runoff.
    let mut positions = voices
        .iter()
        .map(|(point, _, _)| point.x)
        .collect::<Vec<_>>();
    positions.sort_by(f32::total_cmp);
    assert_eq!(positions, [0.5, 1.5, 1.5, 8.5]);
    let loudest = voices.iter().max_by(|a, b| a.1.total_cmp(&b.1)).unwrap();
    assert_eq!(loudest.0.x, 0.5);
}

/// The same receiving site goes from a long fall to a short one and then
/// silence as network changes arrive, even while its old mesh is still present.
#[test]
fn replicated_landing_tracks_height_across_seams_and_unload() {
    let (mut app, _) = audio_client(WaterAudioPlugin, false);
    let world = app.world_mut();
    world.insert_resource(RemoteWorld);
    disable(world, "horizon:ambient.stream");
    disable(world, "horizon:ambient.river");
    let registry = &world.resource::<Blocks>().0;
    let pool = registry.default_state(registry.block_by_name("water").unwrap());
    let falling = registry.with_property(pool, "level", "8").unwrap();
    let cell = IVec3::new(2, 31, 2);
    let (lower, local) = ChunkPos::from_world(cell);
    let (upper, first) = ChunkPos::from_world(cell + IVec3::Y);
    let mut bed = Chunk::Uniform(BlockId::AIR);
    bed.set(local, pool);
    let mut column = Chunk::Uniform(BlockId::AIR);
    for dy in 1..=24 {
        column.set(ChunkPos::from_world(cell + IVec3::Y * dy).1, falling);
    }
    RemoteChunks(world).install_snapshot(
        lower,
        ChunkRevision(1),
        Arc::new(bed),
    );
    RemoteChunks(world).install_snapshot(
        upper,
        ChunkRevision(1),
        Arc::new(column),
    );
    let entity = world.resource::<ChunkMap>().0[&lower];
    let offset = Vec3::new(0.58, 0.5, 0.);
    world
        .entity_mut(entity)
        .insert(WaterImpacts(vec![WaterImpact {
            cell,
            offset,
            light: default(),
        }]));
    let point = cell.as_vec3() + Vec3::splat(0.5) + offset;
    // Infer the capped column height from the independent amplitude and rolloff contract.
    let gain = |height: f32| {
        let d = point.length_squared() / 44_f32.powi(2);
        0.84 * (height / (height + 4.)).sqrt() * (1. - d).powi(2)
            / (1. + 8. * d)
    };
    let tall = settled(world);
    assert_eq!(tall.len(), 1);
    assert_eq!(tall[0].0, point);
    assert!((tall[0].1 - gain(16.)).abs() < 1e-6);
    let second = ChunkPos::from_world(cell + IVec3::Y * 2).1.index() as u16;
    assert!(RemoteChunks(world).apply_delta(
        upper,
        ChunkRevision(1),
        ChunkRevision(2),
        &[(second, CellEdit::Set(BlockId::AIR))],
    ));
    let short = settled(world);
    assert_eq!(short.len(), 1);
    assert!((short[0].1 - gain(1.)).abs() < 1e-6);
    assert!(tall[0].1 > short[0].1);
    assert!(RemoteChunks(world).apply_delta(
        upper,
        ChunkRevision(2),
        ChunkRevision(3),
        &[(first.index() as u16, CellEdit::Set(BlockId::AIR))],
    ));
    assert!(settled(world).is_empty());
    // A ground hit counts the receiving cell itself as the first falling cell.
    assert!(RemoteChunks(world).apply_delta(
        lower,
        ChunkRevision(1),
        ChunkRevision(2),
        &[(local.index() as u16, CellEdit::Set(falling))],
    ));
    assert!((settled(world)[0].1 - gain(1.)).abs() < 1e-6);
    RemoteChunks(world).unload(&[lower, upper]);
    assert!(settled(world).is_empty());
}

/// The outdoor, covered and underwater mixes retain progressively less direct sound.
#[test]
fn listener_cover_and_submersion_reduce_gain_and_filter_the_voice() {
    let (mut app, camera) = audio_client(WaterAudioPlugin, false);
    let world = app.world_mut();
    flows(
        world,
        [WaterFlow {
            cell: IVec3::ZERO,
            level: FluidLevel::FALLING,
            slope: 1.,
        }],
    );
    let reference = settled(world)[0].1;
    assert!(reference > 0.);
    let mut damping = |env: CameraEnvironment, exposed| {
        world.resource_mut::<WeatherFrame>().exposed = exposed;
        world.entity_mut(camera).insert(env);
        let voices = settled(world);
        assert_eq!(voices.len(), 1);
        (voices[0].1 / reference, voices[0].2)
    };
    let mut env = CameraEnvironment::default();
    let outside = damping(env, true);
    let covered = damping(env, false);
    env.cave = 1.;
    let cave = damping(env, true);
    env.underwater = true;
    let submerged = damping(env, false);
    assert!(
        outside.0 > covered.0 && covered.0 > cave.0 && cave.0 > submerged.0
    );
    assert_eq!(outside.1, VoiceLowPass::default());
    assert_ne!(covered.1, outside.1);
    assert_ne!(submerged.1, covered.1);

    // Pin both coefficients at the old roof floor, above it and in open air.
    assert_eq!(outside.0, 1.);
    assert!((submerged.0 - 0.23).abs() < 1e-6);
    assert_eq!(submerged.1, VoiceLowPass::from_hz(760.));
    for (exposed, depth, cover) in [
        (true, 0.25, 0.25_f32),
        (false, 0.25, 0.75),
        (false, 0.875, 0.875),
        (true, 1.25, 1.),
    ] {
        let env = CameraEnvironment::builder().cave(depth).build();
        let hz = 18_000. * (1. - cover).powi(2) + 2100.;
        let (gain, filter) = damping(env, exposed);
        assert!((gain - (1. - 0.62 * cover)).abs() < 1e-6);
        assert_eq!(filter, VoiceLowPass::from_hz(hz));
    }
}

/// PostUpdate exercises the complete spatial path. Running Last lets
/// the real backend cleanup discard unstarted sinks at the end of the test.
#[test]
fn playing_water_fades_reuses_voices_and_obeys_the_hard_limit() {
    let (mut app, camera) = audio_client(WaterAudioPlugin, false);
    let world = app.world_mut();
    let curtain = |y| {
        WaterFlows::from(
            [(0, 0), (8, 0), (0, 8), (8, 8)]
                .map(|(x, z)| WaterFlow {
                    cell: IVec3::new(x, y, z),
                    level: FluidLevel::FALLING,
                    slope: 1.,
                })
                .to_vec(),
        )
    };
    let region = world.spawn(curtain(0)).id();
    world
        .resource_mut::<ChunkMap>()
        .0
        .insert(ChunkPos::default(), region);
    let advance = |world: &mut World, milliseconds| {
        world
            .resource_mut::<Time<Virtual>>()
            .advance_by(Duration::from_millis(milliseconds));
        world.run_schedule(PostUpdate);
        let live = world
            .query::<(Entity, &VoiceVolume)>()
            .iter(world)
            .map(|(id, volume)| (id, volume.0))
            .collect::<Vec<_>>();
        assert!(live.len() <= MAX_LIVE);
        live
    };
    let start = advance(world, 210);
    assert_eq!(start.len(), TARGETS);
    assert!(start.iter().all(|(_, gain)| *gain == 0.));
    // Track the entity through component insertions instead of relying on query order.
    let (id, _) = start[0];
    advance(world, 20);
    let initial = world.get::<VoiceVolume>(id).unwrap().0;
    advance(world, 220);
    let settled = world.get::<VoiceVolume>(id).unwrap().0;
    assert!(initial > 0. && initial < settled);

    // A fader change does not rewrite the source amplitude or restart a decoder.
    world.resource_mut::<SoundMix>().ambient = 0.;
    advance(world, 25);
    assert_eq!(
        world
            .get::<PlaybackSettings>(id)
            .unwrap()
            .volume
            .to_linear(),
        0.
    );
    assert!(world.get::<VoiceVolume>(id).unwrap().0 > 0.);
    world.resource_mut::<SoundMix>().ambient = 1.;
    // Muting the master must preserve both the running loop and its own fade.
    world.resource_mut::<SoundMix>().master = 0.;
    advance(world, 25);
    assert_eq!(
        world
            .get::<PlaybackSettings>(id)
            .unwrap()
            .volume
            .to_linear(),
        0.
    );
    world.resource_mut::<SoundMix>().master = 0.5;
    world.resource_mut::<SoundMix>().effects = 0.;
    advance(world, 25);
    let level = world.get::<VoiceVolume>(id).unwrap().0;
    let restored = world
        .get::<PlaybackSettings>(id)
        .unwrap()
        .volume
        .to_linear();
    assert!(level > 0. && (restored - 0.5 * level).abs() < 1e-6);

    // Replace all four sites simultaneously. Old voices must still be decaying.
    world.entity_mut(region).insert(curtain(8));
    let overlap = advance(world, 220);
    assert_eq!(overlap.len(), MAX_LIVE);
    assert!(world.get::<VoiceVolume>(id).unwrap().0 < settled);
    for _ in 0..20 {
        advance(world, 100);
    }
    assert!(world.get_entity(id).is_err());
    assert_eq!(advance(world, 100).len(), TARGETS);

    world.get_mut::<Camera>(camera).unwrap().is_active = false;
    assert!(!advance(world, 50).is_empty());
    for _ in 0..12 {
        advance(world, 100);
    }
    assert!(advance(world, 50).is_empty());
    world.get_mut::<Camera>(camera).unwrap().is_active = true;
    assert_eq!(advance(world, 50).len(), TARGETS);
    world.run_schedule(Last);
    advance(world, 60);
    world.run_schedule(Last);
    // With no output device, repeatedly surveying the same scene must stay quiet.
    for _ in 0..6 {
        assert!(advance(world, 210).is_empty());
    }
    // Starting a new session is a legitimate opportunity to retry the output device.
    for game in [GameState::Title, GameState::InGame] {
        world.resource_mut::<NextState<GameState>>().set(game);
        world.run_schedule(StateTransition);
    }
    assert_eq!(advance(world, 210).len(), TARGETS);
    world
        .resource_mut::<NextState<GameState>>()
        .set(GameState::Title);
    world.run_schedule(StateTransition);
    assert_eq!(world.query::<&VoiceVolume>().iter(world).count(), 0);
}

/// Two curtain cells on opposite sides of a bin edge form one rushing source.
#[test]
fn coincident_runs_merge_at_tile_boundaries() {
    let (mut app, _) = audio_client(WaterAudioPlugin, false);
    let world = app.world_mut();
    flows(
        world,
        [3, 4].map(|x| WaterFlow {
            cell: IVec3::new(x, 0, 0),
            level: FluidLevel::FALLING,
            slope: 1.,
        }),
    );
    let voices = settled(world);
    assert_eq!(voices.len(), 1);
    assert_eq!(voices[0].0.x, 4.);
}

/// Measure just the game-side system in release mode. Keep a full river
/// surface and an eight-block drop next to the listener for the wet case.
#[test]
#[ignore = "wall-clock release measurement of the client water survey"]
fn water_audio_cpu_cost() {
    let (mut app, _) = audio_client(WaterAudioPlugin, true);
    let world = app.world_mut();
    let registry = &world.resource::<Blocks>().0;
    let pool = registry.default_state(registry.block_by_name("water").unwrap());
    let falling = registry.with_property(pool, "level", "8").unwrap();
    let measure = |world: &mut World, scene, elapsed| {
        world
            .resource_mut::<Time<Virtual>>()
            .advance_by(Duration::from_micros(elapsed));
        for _ in 0..256 {
            world.run_schedule(PostUpdate);
        }
        const UPDATES: u32 = 10_000;
        let start = Instant::now();
        for _ in 0..UPDATES {
            world.run_schedule(PostUpdate);
        }
        let micros =
            start.elapsed().as_secs_f64() * 1_000_000. / f64::from(UPDATES);
        println!(
            "{scene} at {elapsed} us/frame: {micros:.3} us per water update"
        );
    };
    measure(world, "dry", 8_333);
    let mut water = Chunk::Uniform(BlockId::AIR);
    let mut flows = Vec::new();
    let mut sites = Vec::new();
    for x in 0..32 {
        for z in 0..32 {
            let cell = IVec3::new(x, 0, z);
            water.set(ChunkPos::from_world(cell).1, pool);
            flows.push(WaterFlow {
                cell,
                level: FluidLevel::flowing(6),
                slope: 0.18,
            });
            if x == 2 {
                sites.push(WaterImpact {
                    cell,
                    offset: Vec3::Y * 0.5,
                    light: default(),
                });
                for dy in 1..=8 {
                    water.set(
                        ChunkPos::from_world(cell + IVec3::Y * dy).1,
                        falling,
                    );
                }
            }
        }
    }
    RemoteChunks(world).install_snapshot(
        ChunkPos::default(),
        ChunkRevision(1),
        Arc::new(water),
    );
    let entity = world.resource::<ChunkMap>().0[&ChunkPos::default()];
    world
        .entity_mut(entity)
        .insert((WaterFlows::from(flows), WaterImpacts(sites)));
    measure(world, "river and fall", 8_333);
    measure(world, "forced survey", 210_000);
    assert_eq!(world.query::<&VoiceVolume>().iter(world).count(), TARGETS);
}

/// A tiny spill next to a full lake must not be skipped by the sampling stride
/// just because the moving cell happens to have an odd index in mesh order.
#[test]
fn dense_still_surfaces_cannot_hide_a_single_flowing_cell() {
    let (mut app, _) = audio_client(WaterAudioPlugin, false);
    let world = app.world_mut();
    let mut samples: Vec<_> = (0..256)
        .map(|i| WaterFlow {
            cell: IVec3::new(i % 16, 0, i / 16),
            level: FluidLevel::SOURCE,
            slope: 0.,
        })
        .collect();
    samples.insert(
        1,
        WaterFlow {
            cell: IVec3::new(1, 1, 1),
            level: FluidLevel::flowing(5),
            slope: 0.1,
        },
    );
    let region = world.spawn(WaterFlows::from(samples)).id();
    world
        .resource_mut::<ChunkMap>()
        .0
        .insert(ChunkPos::default(), region);
    // With other clips unavailable, only an actual stream can reach the mixer.
    disable(world, "horizon:ambient.river");
    disable(world, "horizon:ambient.waterfall");
    let audible = settled(world);
    assert_eq!(audible.len(), 1);
    assert_eq!(audible[0].0.xz(), Vec2::splat(1.5));
}
