//! Exercise the spatial survey, replicated columns and real headless voice lifecycle.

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
};
use voxel_assets::{Blocks, ContentRules, VoxelAssetsPlugin};
use voxel_audio::{SoundMix, VoxelAudioPlugin};
use voxel_block::{BlockId, FluidLevel};
use voxel_chunk::{Biome, CellEdit, Chunk, ChunkPos};
use voxel_mesh::{WaterFlow, WaterImpact};
use voxel_scene::{WaterFlows, WaterImpacts};
use voxel_world::{ChunkMap, ChunkRevision, RemoteChunks, RemoteWorld};

use super::*;

/// A flat, isolated source and a river can share a water level. Only
/// connected samples from an actual river biome receive the quiet bed.
#[test]
fn level_sources_need_river_metadata_and_real_water() {
    let mut field = SoundField::default();
    let source = WaterFlow {
        cell: IVec3::ZERO,
        level: FluidLevel::SOURCE,
        slope: 0.,
    };
    for biome in [
        None,
        Some(Biome::Lake),
        Some(Biome::DeepOcean),
        Some(Biome::Plains),
    ] {
        field.flow(source, biome, 1.);
        field.select(Vec3::ZERO, &HashSet::new());
        assert!(field.selected.is_empty());
    }
    field.flow(source, Some(Biome::RiverValley), 1.);
    field.select(Vec3::ZERO, &HashSet::new());
    assert_eq!(field.selected.len(), 2);
    assert!(field.selected.iter().all(|e| e.site.cue != Cue::Waterfall));
    field.select(Vec3::ZERO, &HashSet::new());
    assert!(field.selected.is_empty());
}

/// Depth and speed both drive the rushing layer; a curtain without a foot
/// remains audible and does not fabricate a heavy impact.
#[test]
fn depth_slope_and_distance_shape_runoff() {
    let rush = |level, slope| {
        let mut field = SoundField::default();
        field.flow(
            WaterFlow {
                cell: IVec3::ZERO,
                level,
                slope,
            },
            None,
            1.,
        );
        field.select(Vec3::ZERO, &HashSet::new());
        assert!(field.selected.iter().all(|e| e.site.cue != Cue::Waterfall));
        field
            .selected
            .into_iter()
            .find(|e| e.site.cue == Cue::River)
            .unwrap()
    };
    let shallow = rush(FluidLevel::flowing(1), 0.06);
    let deep = rush(FluidLevel::flowing(7), 0.06);
    let steep = rush(FluidLevel::flowing(7), 0.45);
    assert!(shallow.gain(shallow.point) < deep.gain(deep.point));
    assert!(deep.gain(deep.point) < steep.gain(steep.point));
    let curtain = rush(FluidLevel::FALLING, 1.);
    let mut last = curtain.gain(curtain.point);
    for distance in [3., 12., 24., 30.] {
        let gain = curtain.gain(curtain.point + Vec3::X * distance);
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
        let mut field = SoundField::default();
        for &cell in points {
            field.flow(
                WaterFlow {
                    cell,
                    level: FluidLevel::FALLING,
                    slope: 1.,
                },
                None,
                1.,
            );
        }
        field.select(Vec3::splat(0.5), &HashSet::new());
        assert_eq!(field.selected.len(), SoundField::LIMIT);
        assert_eq!(field.selected[0].point.x, 0.);
        assert!(
            field.selected[0].gain(Vec3::ZERO)
                > field.selected[1].gain(Vec3::ZERO)
        );
        field
            .selected
            .into_iter()
            .map(|e| e.site)
            .collect::<Vec<_>>()
    };
    let normal = rank(&points);
    points.reverse();
    assert_eq!(normal, rank(&points));
}

/// A wide cascade should keep the river and brook audible even when
/// every impact point would outrank them on level alone.
#[test]
fn landings_share_the_budget_with_surface_flow() {
    let mut field = SoundField::default();
    for x in [-8., 0., 8., 16.] {
        field.add(Cue::Waterfall, Vec3::X * x, 12.);
    }
    field.add(Cue::Stream, Vec3::X, 1.);
    field.add(Cue::River, Vec3::X, 1.);
    field.select(Vec3::ZERO, &HashSet::new());
    assert_eq!(field.selected.len(), SoundField::LIMIT);
    let count =
        |cue| field.selected.iter().filter(|e| e.site.cue == cue).count();
    assert_eq!(count(Cue::Waterfall), 2);
    assert_eq!(count(Cue::Stream), 1);
    assert_eq!(count(Cue::River), 1);
    assert_eq!(field.selected[0].site.cue, Cue::Waterfall);
}

/// The same receiving site goes from a long fall to a short one and then
/// silence as network changes arrive, even while its old mesh is still present.
#[test]
fn replicated_landing_tracks_height_across_seams_and_unload() {
    let mut world = World::new();
    world.init_resource::<ChunkMap>();
    world.insert_resource(RemoteWorld);
    ContentRules::load_dir(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/content"),
    )
    .unwrap()
    .insert(&mut world);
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
    RemoteChunks(&mut world).install_snapshot(
        lower,
        ChunkRevision(1),
        Arc::new(bed),
    );
    RemoteChunks(&mut world).install_snapshot(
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
    let eye = cell.as_vec3() + Vec3::splat(0.5) + offset;
    let survey = |world: &mut World| {
        world
            .run_system_once(move |scene: WaterScene<'_, '_>| {
                let mut field = SoundField::default();
                scene.sample(eye, &mut field);
                field.select(eye, &HashSet::new());
                (scene.fall_height(cell), field.selected)
            })
            .unwrap()
    };
    let (height, tall) = survey(&mut world);
    assert_eq!(height, 16);
    assert_eq!(tall.len(), 1);
    assert_eq!(tall[0].site.cue, Cue::Waterfall);
    assert_eq!(tall[0].point, eye);
    let second = ChunkPos::from_world(cell + IVec3::Y * 2).1.index() as u16;
    assert!(RemoteChunks(&mut world).apply_delta(
        upper,
        ChunkRevision(1),
        ChunkRevision(2),
        &[(second, CellEdit::Set(BlockId::AIR))],
    ));
    let (height, short) = survey(&mut world);
    assert_eq!(height, 1);
    assert!(tall[0].gain(eye) > short[0].gain(eye));
    assert!(RemoteChunks(&mut world).apply_delta(
        upper,
        ChunkRevision(2),
        ChunkRevision(3),
        &[(first.index() as u16, CellEdit::Set(BlockId::AIR))],
    ));
    assert!(survey(&mut world).1.is_empty());
    // A ground hit counts the receiving cell itself as the first falling cell.
    assert!(RemoteChunks(&mut world).apply_delta(
        lower,
        ChunkRevision(1),
        ChunkRevision(2),
        &[(local.index() as u16, CellEdit::Set(falling))],
    ));
    assert_eq!(survey(&mut world).0, 1);
    RemoteChunks(&mut world).unload(&[lower, upper]);
    assert!(survey(&mut world).1.is_empty());
}

/// The outdoor, covered and underwater mixes retain progressively less direct sound.
#[test]
fn listener_cover_and_submersion_reduce_gain_and_filter_the_voice() {
    // Resolve the real listener so the exposure always comes from its weather frame.
    let mut world = World::new();
    world.init_resource::<Time<Virtual>>();
    world.init_resource::<WeatherFrame>();
    let mut damping = |env: CameraEnvironment, exposed| {
        world.resource_mut::<WeatherFrame>().exposed = exposed;
        world
            .run_system_once(move |listener: Listener<'_, '_>| {
                listener.damping(&env)
            })
            .unwrap()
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
    assert_eq!(submerged, (0.23, VoiceLowPass::from_hz(760.)));
    for (exposed, depth, cover) in [
        (true, 0.25, 0.25_f32),
        (false, 0.25, 0.75),
        (false, 0.875, 0.875),
        (true, 1.25, 1.),
    ] {
        let env = CameraEnvironment::builder().cave(depth).build();
        let hz = 18_000. * (1. - cover).powi(2) + 2100.;
        assert_eq!(
            damping(env, exposed),
            (1. - 0.62 * cover, VoiceLowPass::from_hz(hz))
        );
    }
}

/// Load production clips and a camera without a physical audio device or renderer.
fn client() -> (App, Entity) {
    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins,
        AssetPlugin {
            file_path: concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets")
                .into(),
            ..default()
        },
        ImagePlugin::default(),
        StatesPlugin,
        TransformPlugin,
        VoxelAssetsPlugin,
        VoxelAudioPlugin,
        WaterAudioPlugin,
    ))
    .init_asset::<ShaderBuffer>()
    .register_asset_loader(ImageLoader::new(CompressedImageFormats::empty()))
    .init_resource::<ChunkMap>()
    .init_resource::<WeatherFrame>();
    app.finish();
    app.cleanup();
    let deadline = Instant::now() + Duration::from_secs(15);
    while *app.world().resource::<State<GameState>>().get() != GameState::InGame
    {
        assert!(Instant::now() < deadline, "loading water cues");
        app.update();
        std::thread::yield_now();
    }

    let world = app.world_mut();
    world.resource_mut::<WeatherFrame>().exposed = true;
    let camera = world
        .spawn((
            Camera::default(),
            CameraEnvironment::default(),
            voxel_audio::GAME_LISTENER,
        ))
        .id();
    (app, camera)
}

/// PostUpdate exercises the complete spatial path. Running Last lets
/// the real backend cleanup discard unstarted sinks at the end of the test.
#[test]
fn playing_water_fades_reuses_voices_and_obeys_the_hard_limit() {
    let (mut app, camera) = client();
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
        assert!(live.len() <= WaterMix::LIMIT);
        live
    };
    let start = advance(world, 210);
    assert_eq!(start.len(), SoundField::LIMIT);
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
    assert_eq!(overlap.len(), WaterMix::LIMIT);
    assert!(world.get::<VoiceVolume>(id).unwrap().0 < settled);
    for _ in 0..20 {
        advance(world, 100);
    }
    assert!(world.get_entity(id).is_err());
    assert_eq!(advance(world, 100).len(), SoundField::LIMIT);

    world.get_mut::<Camera>(camera).unwrap().is_active = false;
    assert!(!advance(world, 50).is_empty());
    for _ in 0..12 {
        advance(world, 100);
    }
    assert!(advance(world, 50).is_empty());
    world.get_mut::<Camera>(camera).unwrap().is_active = true;
    assert_eq!(advance(world, 50).len(), SoundField::LIMIT);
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
    assert_eq!(advance(world, 210).len(), SoundField::LIMIT);
    world
        .resource_mut::<NextState<GameState>>()
        .set(GameState::Title);
    world.run_schedule(StateTransition);
    assert_eq!(world.query::<&VoiceVolume>().iter(world).count(), 0);
}

/// Two curtain cells on opposite sides of a bin edge form one rushing source.
#[test]
fn coincident_runs_merge_at_tile_boundaries() {
    let mut field = SoundField::default();
    for x in [3, 4] {
        field.flow(
            WaterFlow {
                cell: IVec3::new(x, 0, 0),
                level: FluidLevel::FALLING,
                slope: 1.,
            },
            None,
            1.,
        );
    }
    field.select(Vec3::X * 4., &HashSet::new());
    assert_eq!(field.selected.len(), 1);
    assert_eq!(field.selected[0].point.x, 4.);
}

/// Measure just the game-side system in release mode. Keep a full river
/// surface and an eight-block drop next to the listener for the wet case.
#[test]
#[ignore = "wall-clock release measurement of the client water survey"]
fn water_audio_cpu_cost() {
    let (mut app, _) = client();
    let world = app.world_mut();
    let registry = &world.resource::<Blocks>().0;
    let pool = registry.default_state(registry.block_by_name("water").unwrap());
    let falling = registry.with_property(pool, "level", "8").unwrap();
    let mut system = IntoSystem::into_system(WaterAudio::listen);
    system.initialize(world);
    let measure = |system: &mut dyn System<In = (), Out = ()>,
                   world: &mut World,
                   scene,
                   elapsed| {
        world
            .resource_mut::<Time<Virtual>>()
            .advance_by(Duration::from_micros(elapsed));
        for _ in 0..256 {
            system.run((), world).unwrap();
        }
        const UPDATES: u32 = 10_000;
        let start = Instant::now();
        for _ in 0..UPDATES {
            system.run((), world).unwrap();
        }
        let micros =
            start.elapsed().as_secs_f64() * 1_000_000. / f64::from(UPDATES);
        println!(
            "{scene} at {elapsed} us/frame: {micros:.3} us per water update"
        );
    };
    measure(&mut system, world, "dry", 8_333);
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
    measure(&mut system, world, "river and fall", 8_333);
    measure(&mut system, world, "forced survey", 210_000);
    assert_eq!(
        world.query::<&VoiceVolume>().iter(world).count(),
        SoundField::LIMIT
    );
}

/// A tiny spill next to a full lake must not be skipped by the sampling stride
/// just because the moving cell happens to have an odd index in mesh order.
#[test]
fn dense_still_surfaces_cannot_hide_a_single_flowing_cell() {
    let (mut app, _) = client();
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
    let audible = world
        .run_system_once(|scene: WaterScene<'_, '_>| {
            let mut field = SoundField::default();
            scene.sample(Vec3::ZERO, &mut field);
            field.select(Vec3::ZERO, &HashSet::new());
            field.selected
        })
        .unwrap();
    assert!(audible.iter().any(|e| e.site.cue == Cue::Stream));
}
