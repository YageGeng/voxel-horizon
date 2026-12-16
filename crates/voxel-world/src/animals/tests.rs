//! Real registry, real Bevy chunk lifetimes and a deterministic zero-height test meadow.

use super::*;
use crate::{ChunkData, ChunkRevision};
use bevy::ecs::system::RunSystemOnce;
use std::{
    path::Path,
    sync::{Arc, OnceLock},
};
use voxel_assets::{Blocks, ContentRules};
use voxel_block::BlockId;
use voxel_chunk::{Biome, BiomeTile};

/// Share the pack while keeping every test's registry of active lives independent.
fn rules() -> &'static ContentRules {
    static PACK: OnceLock<ContentRules> = OnceLock::new();
    PACK.get_or_init(|| {
        ContentRules::load_dir(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/content"),
        )
        .expect("pack")
    })
}

/// Assemble complete stacks with compact air and soil slices and no mesh or rendering systems.
fn meadow(biome: Biome, radius: i32) -> World {
    let mut world = World::new();
    let rules = rules();
    let generator =
        Generator::from_settings(&rules.worldgen, &rules.blocks.0, None)
            .expect("terrain");
    let grass = rules.blocks.0.default_state(
        rules
            .blocks
            .0
            .block_by_id(&generator.config().blocks.grass)
            .expect("grass"),
    );
    world.insert_resource(rules.blocks.clone());
    world.insert_resource(rules.animal_foods.clone());
    world.insert_resource(generator);
    let mut map = ChunkMap::default();
    let air = Arc::new(Chunk::Uniform(BlockId::AIR));
    let soil = Arc::new(Chunk::Uniform(grass));
    let tile = Arc::new(BiomeTile {
        cells: [biome; BiomeTile::CELLS],
    });
    for x in -radius..=radius {
        for z in -radius..=radius {
            for y in ChunkPos::MIN_Y..ChunkPos::MAX_Y {
                let chunk = if y < 0 { &soil } else { &air };
                let entity = world.spawn(ChunkData(Arc::clone(chunk))).id();
                map.0.insert(ChunkPos(IVec3::new(x, y, z)), entity);
            }
            map.0.set_biomes(IVec2::new(x, z), Arc::clone(&tile));
        }
    }
    world.insert_resource(map);
    world
}

/// A complete, valid disk record for a chosen saved habitat.
fn record(home: [i32; 2], position: Vec3, kind: AnimalKind) -> AnimalRecord {
    AnimalRecord::builder()
        .home(home)
        .slot(0)
        .kind(kind)
        .position(position)
        .yaw(0.)
        .last_safe(position)
        .roam_center(position)
        .build()
}

/// Replace a test block through a new chunk snapshot and a real revision increment.
fn edit(world: &mut World, cell: IVec3, id: BlockId) {
    let (pos, local) = ChunkPos::from_world(cell);
    let entity = *world.resource::<ChunkMap>().0.get(&pos).expect("column");
    let mut data = world.get_mut::<ChunkData>(entity).expect("chunk");
    Arc::make_mut(&mut data.0).set(local, id);
    world.get_mut::<ChunkRevision>(entity).expect("revision").0 += 1;
}

/// Two visitors alternate at a transferred birth slot. Every cycle runs actual far ticks
/// and returns through the installed-column gate, never calling the parking routine by hand.
#[test]
fn shared_slots_survive_a_hundred_round_trips() {
    let mut world = meadow(Biome::Meadow, 3);
    let saved = record([0, 0], Vec3::new(-4.5, 0., 52.5), AnimalKind::Sailbuck);
    let key = saved.key();
    world.insert_resource(Animals::try_from(vec![saved]).unwrap());
    let visit = world.register_system(
        move |In((first, count, players)): In<(
            u64,
            u64,
            [AnimalVisitor; 2],
        )>,
              terrain: AnimalTerrain<'_, '_>,
              mut animals: ResMut<'_, Animals>| {
            for tick in first..first + count {
                animals.step(&terrain, &players, tick);
                assert!(
                    animals.stats.probe_reads <= 4096
                        && animals.stats.candidates <= 4
                );
                assert_ne!(
                    animals.active.contains_key(&key),
                    animals.dormant.contains_key(&key)
                );
            }
            let records = animals.snapshot().unwrap();
            assert!(
                records.windows(2).all(|pair| pair[0].key() < pair[1].key())
            );
            assert_eq!(records.iter().filter(|r| r.key() == key).count(), 1);
        },
    );
    let mut tick = 1;
    let mut players = [
        AnimalVisitor {
            id: 1,
            position: Vec3::ZERO,
            hand: None,
        },
        AnimalVisitor {
            id: 2,
            position: Vec3::ZERO,
            hand: None,
        },
    ];
    for trip in 0..100 {
        let near = world.resource::<Animals>().dormant[&key].position;
        for (i, player) in players.iter_mut().enumerate() {
            let side = if i == 0 { -1. } else { 1. };
            player.position = near + Vec3::X * (side * 20.);
        }
        if trip % 10 == 0 {
            // Remove and reinstall a full vertical stack. Recreate entities so even
            // equal revisions cannot keep a witness from the preceding lifetime.
            let column = ChunkPos::from_world(near.floor().as_ivec3()).0.0.xz();
            let tile = Arc::clone(
                world.resource::<ChunkMap>().0.biomes(column).unwrap(),
            );
            let mut layers = Vec::new();
            for y in ChunkPos::MIN_Y..ChunkPos::MAX_Y {
                let pos = ChunkPos(IVec3::new(column.x, y, column.y));
                let old =
                    world.resource_mut::<ChunkMap>().0.remove(&pos).unwrap();
                let data = world.get::<ChunkData>(old).unwrap().clone();
                world.despawn(old);
                layers.push((pos, data));
            }
            world.run_system_with(visit, (tick, 2, players)).unwrap();
            tick += 2;
            assert!(world.resource::<Animals>().dormant.contains_key(&key));
            for (pos, data) in layers {
                let entity = world.spawn(data).id();
                world.resource_mut::<ChunkMap>().0.insert(pos, entity);
            }
            world.resource_mut::<ChunkMap>().0.set_biomes(column, tile);
        }
        world.run_system_with(visit, (tick, 1, players)).unwrap();
        tick += 1;
        {
            let mut animals = world.resource_mut::<Animals>();
            let body = animals.active.get_mut(&key).unwrap();
            assert_eq!(body.replication_id, None, "reused lifetime {trip}");
            // The server assigns a unique ID to each new, unassigned lifetime.
            body.replication_id = Some(trip + 1);
            assert!(body.position().distance(near) < 0.2);
        }
        let leaving = (trip % 2) as usize;
        players[leaving].position = near + Vec3::X * 200.;
        world.run_system_with(visit, (tick, 12, players)).unwrap();
        tick += 12;
        assert_eq!(world.resource::<Animals>().active[&key].far_ticks, 0);
        players[1 - leaving].position = near - Vec3::X * 200.;
        world.run_system_with(visit, (tick, 149, players)).unwrap();
        tick += 149;
        assert_eq!(world.resource::<Animals>().active[&key].far_ticks, 149);
        world.run_system_with(visit, (tick, 1, players)).unwrap();
        tick += 1;
        assert!(world.resource::<Animals>().dormant.contains_key(&key));
    }
    // Finally return to the animal that actually timed out on the hundredth departure.
    let near = world.resource::<Animals>().dormant[&key].position;
    players[0].position = near + Vec3::X * 18.;
    world.run_system_with(visit, (tick, 1, players)).unwrap();
    assert_eq!(
        world.resource::<Animals>().active[&key].replication_id,
        None
    );
}

/// Keep the transferred birth slot occupied and reject the fifth resident without moving anyone.
#[test]
fn region_caps_and_eviction_preserve_interacted_animals() {
    assert_eq!(Census::cell(Vec3::new(-0.1, 0., -64.1)), [-1, -2]);
    let mut records = Vec::new();
    for x in -8..0 {
        for z in -8..0 {
            for slot in 0..2 {
                let key = AnimalKey { home: [x, z], slot };
                if !key.valid() {
                    continue;
                }
                let mut saved = record(
                    key.home,
                    Vec3::new(x as f32 * 64., 0., z as f32 * 64.),
                    AnimalKind::Hazelcurl,
                );
                saved.slot = slot;
                records.push(saved);
            }
        }
    }
    assert_eq!(records.len(), 96);
    let mut overflow = records.clone();
    overflow.push(record(
        [1, 1],
        Vec3::new(-1., 0., -1.),
        AnimalKind::Sailbuck,
    ));
    assert!(Animals::try_from(overflow).is_err());
    let mut moving = Animals::try_from(records.clone()).expect("exactly full");
    let first = records[0];
    assert!(moving.census.transfer(
        first.key(),
        first.position,
        Vec3::new(-1., 0., -1.)
    ));
    let mut ordinary = Vec::new();
    for x in 0..300 {
        let mut saved =
            record([x, 0], Vec3::X * (64 * x) as f32, AnimalKind::Sailbuck);
        saved.retained = x < 10;
        // This fixture exercises parked overflow, not active-at-save reservations.
        if !saved.retained {
            saved.parked_order = Some(u16::try_from(x - 10).unwrap());
        }
        ordinary.push(saved);
    }
    let mut animals = Animals::try_from(ordinary).expect("active plus cached");
    let animals = meadow(Biome::Plains, 0)
        .run_system_once(move |terrain: AnimalTerrain<'_, '_>| {
            animals.step(&terrain, &[], 1);
            std::mem::take(&mut animals)
        })
        .expect("trim at world step");
    assert_eq!(animals.dormant_count(), 266);
    assert!(
        animals
            .snapshot()
            .unwrap()
            .iter()
            .take(10)
            .all(|r| r.retained)
    );
    assert!(!animals.dormant.contains_key(&AnimalKey {
        home: [10, 0],
        slot: 0
    }));
}

/// An unavailable or sealed position keeps its identity until an actual edit opens space.
#[test]
fn blocked_wake_waits_for_replacement_geometry() {
    let mut world = meadow(Biome::Plains, 1);
    let stone = world
        .resource::<Blocks>()
        .0
        .block_by_name("stone")
        .expect("stone");
    let stone = world.resource::<Blocks>().0.default_state(stone);
    for x in -4..=4 {
        for z in -4..=4 {
            for y in 0..=3 {
                edit(&mut world, IVec3::new(x, y, z), stone);
            }
        }
    }
    let position = Vec3::new(0.5, 0., 0.5);
    let animal = record([-1, -1], position, AnimalKind::Hazelcurl);
    world.insert_resource(Animals::try_from(vec![animal]).expect("record"));
    let run = |terrain: AnimalTerrain<'_, '_>,
               mut animals: ResMut<'_, Animals>| {
        let player = AnimalVisitor {
            id: 7,
            position: Vec3::X * 10.,
            hand: None,
        };
        for tick in 1..=100 {
            animals.step(&terrain, &[player], tick);
        }
    };
    world.run_system_once(run).expect("blocked");
    assert_eq!(world.resource::<Animals>().dormant_count(), 1);
    edit(&mut world, IVec3::ZERO, BlockId::AIR);
    world.run_system_once(run).expect("opened");
    let animals = world.resource::<Animals>();
    assert_eq!(animals.dormant_count(), 0);
    assert_eq!(animals.active.len(), 1);
    assert_eq!(animals.active[&animal.key()].position().xz(), position.xz());
}

/// Use a one-cell lane with the same shipped solid walls, gates and half slabs as play.
fn lane(obstacle: &str) -> World {
    let mut world = meadow(Biome::Plains, 1);
    let registry = &rules().blocks.0;
    let wall = registry.state_by_name("stone").expect("stone");
    for x in -1..=6 {
        for z in -1..=1 {
            if z == 0 && x != -1 && x != 6 {
                continue;
            }
            for y in 0..=2 {
                edit(&mut world, IVec3::new(x, y, z), wall);
            }
        }
    }
    edit(
        &mut world,
        IVec3::X * 2,
        registry.state_by_name(obstacle).expect("obstacle"),
    );
    world
}

/// Drive only the real planner and mover, isolating terrain decisions from randomized grazing.
fn walk_lane(
    world: &mut World,
    kind: AnimalKind,
    ticks: u64,
) -> (Vec3, f32, usize) {
    world
        .run_system_once(move |terrain: AnimalTerrain<'_, '_>| {
            use crate::ReadVoxels;
            let start = Vec3::new(0.5, 0., 0.5);
            let animal = record([0, 0], start, kind);
            let mut animals =
                Animals::try_from(vec![animal]).expect("valid record");
            let visitor = AnimalVisitor {
                id: 9,
                position: Vec3::X * 15.,
                hand: None,
            };
            animals.step(&terrain, &[visitor], 1);
            let live = animals.active.get_mut(&animal.key()).expect("awake");
            live.transition(AnimalAction::Walk, 2);
            live.nav
                .seek(navigation::Goal::Land(Vec3::new(4.5, 0., 0.5)), 2);
            let mut high = 0.0_f32;
            let mut jumps = 0;
            for tick in 2..ticks + 2 {
                animals.stats = WildlifeStats::default();
                animals.navigate(&terrain, tick);
                animals.advance(&terrain, &[visitor], tick);
                let live = &animals.active[&animal.key()];
                assert_eq!(
                    voxel_physics::VoxelCollider::new(&terrain.reader.view())
                        .separation(live.bounds()),
                    Some(Vec3::ZERO)
                );
                high = high.max(live.position().y);
                jumps += animals.stats.jumps;
                assert!(
                    animals.stats.expansions <= 32
                        && animals.stats.jumps <= 8
                        && animals.stats.neighbors <= 1024
                );
            }
            (animals.active[&animal.key()].position(), high, jumps)
        })
        .expect("movement")
}

/// Whole blocks require an arc, slabs a grounded step, closed gates and low roofs neither.
#[test]
fn gait_clearance_and_shallows_use_real_shapes() {
    use AnimalKind::*;
    let (feet, high, jumps) = walk_lane(&mut lane("stone_slab"), Sailbuck, 200);
    assert!(
        feet.x > 4. && (high - 0.5).abs() < 0.01 && jumps == 0,
        "{feet} {high} {jumps}"
    );
    // Launch and ceiling clearance depend on body width, height and actual walking speed.
    for kind in AnimalKind::ALL {
        let (feet, high, jumps) = walk_lane(&mut lane("stone"), kind, 240);
        assert!(
            feet.x > 4. && high > 1.01 && jumps > 0,
            "{kind:?} {feet} {high} {jumps}"
        );
        let mut low = lane("stone");
        for x in 1..=2 {
            edit(
                &mut low,
                IVec3::new(x, if kind == Hazelcurl { 1 } else { 2 }, 0),
                rules().blocks.0.state_by_name("stone").unwrap(),
            );
        }
        assert!(walk_lane(&mut low, kind, 240).0.x < 1.7);
        let blocked = walk_lane(
            &mut lane("oak_fence_gate[facing=east,open=false]"),
            kind,
            220,
        );
        assert!(blocked.0.x < 1.6, "{kind:?} {blocked:?}");
        let open = walk_lane(
            &mut lane("oak_fence_gate[facing=east,open=true]"),
            kind,
            220,
        );
        assert!(open.0.x > 4., "{kind:?} {open:?}");
        let wet = walk_lane(&mut lane("water[level=6]"), kind, 220);
        assert_eq!(wet.0.x > 4., kind == Reedheron, "{kind:?} {wet:?}");
        assert!(walk_lane(&mut lane("water"), kind, 220).0.x < 1.6);
    }
}

/// Installed chunk identity is part of the path even when a replacement starts at revision zero.
#[test]
fn routes_expire_on_edits_or_reinstallation_and_unsupported_feet_fall() {
    let mut world = lane("stone_slab");
    let record = record([0, 0], Vec3::new(0.5, 0., 0.5), AnimalKind::Sailbuck);
    let key = record.key();
    world.insert_resource(Animals::try_from(vec![record]).unwrap());
    let plan = move |terrain: AnimalTerrain<'_, '_>,
                     mut animals: ResMut<'_, Animals>| {
        let visitor = AnimalVisitor {
            id: 4,
            position: Vec3::X * 20.,
            hand: None,
        };
        animals.step(&terrain, &[visitor], 1);
        let animal = animals.active.get_mut(&key).unwrap();
        animal.nav.stop();
        animal
            .nav
            .seek(navigation::Goal::Land(Vec3::new(4.5, 0., 0.5)), 2);
        animals.navigate(&terrain, 2);
        let animal = animals.active.get_mut(&key).unwrap();
        assert!(
            animal
                .nav
                .waypoint(&terrain, animal.position(), 2)
                .is_some()
        );
    };
    let check = move |terrain: AnimalTerrain<'_, '_>,
                      mut animals: ResMut<'_, Animals>| {
        let animal = animals.active.get_mut(&key).unwrap();
        assert!(
            animal
                .nav
                .waypoint(&terrain, animal.position(), 3)
                .is_none()
        );
    };
    world.run_system_once(plan).unwrap();
    let pos = ChunkPos(IVec3::ZERO);
    let old = *world.resource::<ChunkMap>().0.get(&pos).unwrap();
    let replacement = world
        .spawn((
            world.get::<ChunkData>(old).unwrap().clone(),
            *world.get::<ChunkRevision>(old).unwrap(),
        ))
        .id();
    world.resource_mut::<ChunkMap>().0.insert(pos, replacement);
    world.despawn(old);
    world.run_system_once(check).unwrap();
    world.run_system_once(plan).unwrap();
    edit(
        &mut world,
        IVec3::X * 3,
        rules().blocks.0.state_by_name("water").unwrap(),
    );
    world.run_system_once(check).unwrap();
    edit(&mut world, IVec3::X * 3, BlockId::AIR);
    world.run_system_once(plan).unwrap();
    for x in 0..=1 {
        for y in -3..0 {
            edit(&mut world, IVec3::new(x, y, 0), BlockId::AIR);
        }
    }
    world.run_system_once(check).unwrap();
    world
        .run_system_once(
            move |terrain: AnimalTerrain<'_, '_>,
                  mut animals: ResMut<'_, Animals>| {
                for tick in 4..40 {
                    animals.advance(&terrain, &[], tick);
                }
                let feet = animals.active[&key].position();
                assert!((feet.y + 3.).abs() < 0.01, "{feet}");
            },
        )
        .unwrap();
}

/// Water rescue swims to a reachable bank, but an isolated pool never kills or duplicates a life.
#[test]
fn flooded_animals_recover_to_a_bank_or_remain_afloat() {
    for sealed in [false, true] {
        let mut world = meadow(Biome::Plains, 1);
        let registry = &rules().blocks.0;
        for x in -2_i32..=2 {
            for z in -2_i32..=2 {
                let rim = x.abs() == 2 || z.abs() == 2;
                let height = if rim && sealed { 4 } else { 1 };
                let id = registry
                    .state_by_name(if rim { "stone" } else { "water" })
                    .unwrap();
                for y in 0..height {
                    edit(&mut world, IVec3::new(x, y, z), id);
                }
            }
        }
        world
            .run_system_once(move |terrain: AnimalTerrain<'_, '_>| {
                let r = record(
                    [0, 0],
                    Vec3::new(0.5, 0., 0.5),
                    AnimalKind::Sailbuck,
                );
                let mut animals = Animals::try_from(vec![r]).unwrap();
                let visitor = AnimalVisitor {
                    id: 4,
                    position: Vec3::X * 20.,
                    hand: None,
                };
                for tick in 1..=if sealed { 900 } else { 70 } {
                    animals.step(&terrain, &[visitor], tick);
                    assert_eq!(animals.active.len(), 1);
                }
                let animal = &animals.active[&r.key()];
                assert_eq!(
                    animal.action == AnimalAction::Recover,
                    sealed,
                    "{:?} {}",
                    animal.action,
                    animal.position()
                );
                assert!(animal.position().y > 0.55, "{}", animal.position());
            })
            .unwrap();
    }
}

/// Fluid simulation itself must invalidate a previously usable route, without any mesh observer.
#[test]
fn flowing_water_advances_physical_chunk_revision() {
    use crate::{FluidTicks, ReadVoxels, VoxelWorld};
    let mut world = meadow(Biome::Plains, 1);
    world.init_resource::<FluidTicks>();
    world.init_resource::<Time>();
    let source = IVec3::new(8, 0, 8);
    let water = rules().blocks.0.state_by_name("water").unwrap();
    world
        .run_system_once(move |mut edit: VoxelWorld<'_, '_>| {
            edit.set_block(source, water).unwrap();
            assert_eq!(edit.block(source + IVec3::X), Some(BlockId::AIR));
        })
        .unwrap();
    let owner = world.resource::<ChunkMap>().0[&ChunkPos::default()];
    let before = *world.get::<ChunkRevision>(owner).unwrap();
    world.resource_mut::<Time>().advance_by(FluidTicks::DELAY);
    world
        .run_system_once(FluidTicks::flow)
        .expect("run scheduled water");
    assert!(world.get::<ChunkRevision>(owner).unwrap().0 > before.0);
    world
        .run_system_once(move |terrain: AnimalTerrain<'_, '_>| {
            let flowed = terrain.reader.block(source + IVec3::X).unwrap();
            assert!(terrain.reader.registry().state(flowed).fluid.is_some());
        })
        .unwrap();
}

/// Service means a usable waypoint for each key, even when several jump edges must resume.
#[test]
fn crowded_routes_share_a_fixed_budget_and_every_request_gets_service() {
    for blocked in [true, false] {
        let mut world = meadow(Biome::Plains, 3);
        let mut animals = Animals::default();
        let stone = rules().blocks.0.state_by_name("stone").unwrap();
        for i in 0..64 {
            let cell = IVec3::new(i % 8 * 12 - 44, 0, i / 8 * 12 - 44);
            let position = cell.as_vec3() + Vec3::new(0.5, 0., 0.5);
            let r = record([i, 0], position, AnimalKind::Sailbuck);
            let mut animal = Animal::builder().record(r).started(1).build();
            animal
                .nav
                .seek(navigation::Goal::Land(position + Vec3::X * 4.), 1);
            animals.active.insert(r.key(), animal);
            for offset in [IVec3::X, IVec3::NEG_X, IVec3::Z, IVec3::NEG_Z] {
                // The negative control has the same requests but no possible exit.
                for y in 0..if blocked { 3 } else { 1 } {
                    edit(&mut world, cell + offset + IVec3::Y * y, stone);
                }
            }
        }
        world.run_system_once(move |terrain: AnimalTerrain<'_, '_>| {
            let mut served = BTreeMap::new();
            let mut peak_jumps = 0;
            let mut deferred = false;
            for tick in 1..=64 {
                animals.stats = WildlifeStats::default();
                animals.navigate(&terrain, tick);
                let stats = animals.stats;
                assert!(stats.expansions <= 256 && stats.neighbors <= 1024
                    && stats.searches <= 8 && stats.jumps <= 8);
                peak_jumps = peak_jumps.max(stats.jumps);
                deferred |= stats.jumps == 8 && stats.searches > 0;
                for (&key, animal) in &mut animals.active {
                    if animal.nav.waypoint(&terrain, animal.position(), tick).is_some() {
                        served.entry(key).or_insert(tick);
                    }
                }
                if blocked && stats.waiting == 0 {
                    assert!(served.is_empty());
                    assert!(animals.active.values().all(|animal| animal.nav.failed_since.is_some() && animal.nav.retry > tick));
                    return;
                }
                if served.len() == 64 {
                    assert!(!blocked && deferred && peak_jumps == 8);
                    let last = served.values().max().unwrap();
                    println!("64 ledge routes serviced by tick {last}, peak jump previews {peak_jumps}");
                    assert!(*last <= 48, "service took {last} ticks");
                    return;
                }
            }
            panic!("blocked={blocked}, {} routes actually served, {:?}", served.len(), animals.stats);
        }).unwrap();
    }
}

/// Real grass and a visible threat exercise the normal staggered decision loop without edits.
#[test]
fn grazing_and_flight_are_non_destructive() {
    let mut world = meadow(Biome::Plains, 1);
    let grass = rules()
        .blocks
        .0
        .state_by_name("veloren_flora[source_sprite=ShortGrass]")
        .expect("short grass");
    for x in -7..=7 {
        for z in -7..=7 {
            edit(&mut world, IVec3::new(x, 0, z), grass);
        }
    }
    world
        .run_system_once(move |terrain: AnimalTerrain<'_, '_>| {
            use crate::ReadVoxels;
            let r =
                record([0, 0], Vec3::new(0.5, 0., 0.5), AnimalKind::Sailbuck);
            let mut animals = Animals::try_from(vec![r]).unwrap();
            let mut visitor = AnimalVisitor {
                id: 7,
                position: Vec3::X * 15.,
                hand: None,
            };
            let mut grazed = false;
            for tick in 1..=155 {
                animals.step(&terrain, &[visitor], tick);
                grazed |=
                    animals.active[&r.key()].action == AnimalAction::Forage;
            }
            assert!(grazed);
            let feet = animals.active[&r.key()].position();
            visitor.position = feet - Vec3::X * 3.;
            for tick in 156..=183 {
                animals.step(&terrain, &[visitor], tick);
            }
            let animal = &animals.active[&r.key()];
            assert_eq!(animal.action, AnimalAction::Flee);
            assert!(animal.position().x > feet.x + 2.);
            assert_eq!(terrain.reader.block(IVec3::X), Some(grass));
            assert_eq!(animals.snapshot().unwrap().len(), 1);
        })
        .unwrap();
}

/// All three gaits can keep up with an ordinary 64-block walk and can be left by sprinting.
#[test]
fn visible_food_leads_over_cell_boundaries_and_stops_on_switch() {
    let mut world = meadow(Biome::Plains, 4);
    world
        .run_system_once(|terrain: AnimalTerrain<'_, '_>| {
            for kind in AnimalKind::ALL {
                let start = Vec3::new(-3.5, 0., 0.5);
                let record = record([-1, 0], start, kind);
                let mut animals = Animals::try_from(vec![record]).unwrap();
                let mut player = AnimalVisitor {
                    id: 1,
                    position: start + Vec3::X * 3.,
                    hand: terrain.foods.diet(kind).first().copied(),
                };
                for tick in 1..=460 {
                    if tick > 10 {
                        player.position.x += 4.3 / 30.;
                    }
                    animals.step(&terrain, &[player], tick);
                    let animal = &animals.active[&record.key()];
                    if tick >= 6 {
                        assert_eq!(
                            animal.following(),
                            Some(1),
                            "{kind:?} tick {tick} at {}",
                            animal.position()
                        );
                        assert!(
                            animal.position().distance(player.position) < 10.,
                            "{kind:?} {tick}"
                        );
                    }
                }
                for tick in 461..=530 {
                    animals.step(&terrain, &[player], tick);
                }
                let animal = &animals.active[&record.key()];
                assert!(animal.record.retained);
                assert!(
                    animal.position().distance(player.position) <= 2.5,
                    "{kind:?}: {}",
                    animal.position()
                );
                let stopped = animal.position();
                let hand = player.hand.take();
                animals.step(&terrain, &[player], 531);
                let animal = &animals.active[&record.key()];
                assert_eq!(animal.following(), None);
                assert!(animal.position().distance(stopped) < 0.2);
                assert!(animal.record.roam_center.distance(stopped) < 0.2);
                player.hand = hand;
                for tick in 532..=1120 {
                    if tick > 545 {
                        player.position.x += 5.6 / 30.;
                    }
                    animals.step(&terrain, &[player], tick);
                    if tick >= 550
                        && animals.active[&record.key()].following().is_none()
                    {
                        break;
                    }
                }
                assert!(animals.active[&record.key()].following().is_none());
            }
        })
        .unwrap();
}

/// Current leaders retain priority, shared cooldowns survive parking, and calm expires on disconnect.
#[test]
fn leadership_has_a_limit_and_eating_expires_without_replaying() {
    let mut world = meadow(Biome::Plains, 1);
    world
        .run_system_once(|terrain: AnimalTerrain<'_, '_>| {
            let kind = AnimalKind::Sailbuck;
            let food = terrain.foods.diet(kind)[0];
            let mut records = Vec::new();
            for i in 0..4 {
                records.push(record(
                    [i, 0],
                    Vec3::new(i as f32 + 1.5, 0., 0.5),
                    kind,
                ));
            }
            let mut animals = Animals::try_from(records).unwrap();
            let a = AnimalVisitor {
                id: 1,
                position: Vec3::new(2., 0., 5.),
                hand: Some(food),
            };
            let b = AnimalVisitor {
                id: 2,
                position: Vec3::new(2., 0., 3.),
                hand: Some(food),
            };
            for tick in 1..=8 {
                animals.step(&terrain, &[a], tick);
            }
            assert_eq!(
                animals
                    .active
                    .values()
                    .filter(|a| a.following() == Some(1))
                    .count(),
                3
            );
            for tick in 9..=20 {
                animals.step(&terrain, &[a, b], tick);
            }
            assert_eq!(
                animals
                    .active
                    .values()
                    .filter(|a| a.following() == Some(1))
                    .count(),
                3
            );
            assert_eq!(
                animals
                    .active
                    .values()
                    .filter(|a| a.following() == Some(2))
                    .count(),
                1
            );
            let key = *animals.active.keys().next().unwrap();
            animals.active.get_mut(&key).unwrap().fed(1, 20);
            let mut feeder = a;
            feeder.hand = None;
            for tick in 21..50 {
                animals.step(&terrain, &[feeder], tick);
                assert_eq!(animals.active[&key].action, AnimalAction::Eat);
            }
            animals.step(&terrain, &[feeder], 50);
            assert_eq!(animals.active[&key].cooldown(), 120);
            assert_eq!(animals.active[&key].action, AnimalAction::Idle);
            let saved = animals.snapshot().unwrap();
            let stored = serde_json::to_value(&saved).unwrap();
            assert!(stored[0].get("replication_id").is_none());
            let mut reopened = Animals::try_from(saved).unwrap();
            reopened.step(&terrain, &[feeder], 51);
            assert_eq!(reopened.active[&key].cooldown(), 120);
            assert_ne!(reopened.active[&key].action, AnimalAction::Eat);
            animals.active.get_mut(&key).unwrap().forget(1, 50);
            for tick in 51..=58 {
                animals.step(&terrain, &[feeder], tick);
            }
            assert_eq!(animals.active[&key].action, AnimalAction::Flee);
        })
        .unwrap();
}

/// Generate real layers only in the fixture. A production birth probe cannot invoke the sampler.
fn natural_cell(generator: &Generator, home: [i32; 2]) -> World {
    let mut world = World::new();
    world.insert_resource(rules().blocks.clone());
    world.insert_resource(rules().animal_foods.clone());
    world.insert_resource(generator.clone());
    let mut map = ChunkMap::default();
    for x in home[0] * 2 - 1..=home[0] * 2 + 2 {
        for z in home[1] * 2 - 1..=home[1] * 2 + 2 {
            let column = ChunkPos(IVec3::new(x, 0, z));
            let biomes =
                generator.0.biome_tile(column).expect("sampled column");
            for y in ChunkPos::MIN_Y..ChunkPos::MAX_Y {
                let pos = ChunkPos(IVec3::new(x, y, z));
                let entity = world
                    .spawn(ChunkData(Arc::new(generator.generate(pos))))
                    .id();
                map.0.insert(pos, entity);
            }
            map.0.set_biomes(column.0.xz(), biomes);
        }
    }
    world.insert_resource(map);
    world
}

/// Exercise the complete paused-probe state, never overriding the species, height or slot result.
fn first_birth(generator: &Generator, key: AnimalKey) -> Option<AnimalRecord> {
    let mut world = natural_cell(generator, key.home);
    let [x, z] = key.home.map(|v| v * 64 + 32);
    let player = AnimalVisitor {
        id: 0,
        hand: None,
        position: Vec3::new(
            x as f32 + 0.5,
            generator.0.surface_height(x, z) as f32 + 1.,
            z as f32 + 0.5,
        ),
    };
    world
        .run_system_once(move |terrain: AnimalTerrain<'_, '_>| {
            let mut probe = Probe::default();
            for tick in 1..=300 {
                if probe.retry > tick {
                    continue;
                }
                let mut stats = WildlifeStats::default();
                let record =
                    probe.advance(key, &terrain, &[player], tick, &mut stats);
                assert!(stats.probe_reads <= 4096 && stats.candidates == 1);
                if record.is_some() {
                    return record;
                }
            }
            None
        })
        .expect("natural probe")
}

/// Reproduce natural births from the shipped seed across dry habitats and both freshwater banks.
#[test]
fn natural_habitats_accept_their_own_species() {
    use AnimalKind::*;
    use Biome::*;
    let generator = Generator::from_settings(
        &rules().worldgen,
        &rules().blocks.0,
        Some(voxel_core::WorldSeed(20261128)),
    )
    .unwrap();
    for (home, slot, kind, habitat) in [
        ([1, -1], 0, Sailbuck, Meadow),
        ([-1, -4], 0, Sailbuck, Savanna),
        ([0, 0], 1, Hazelcurl, Forest),
        ([-4, 1], 0, Hazelcurl, MixedForest),
        ([0, 0], 0, Reedheron, RiverValley),
        ([-13, 23], 1, Reedheron, Lake),
    ] {
        let key = AnimalKey { home, slot };
        let record =
            first_birth(&generator, key).expect("eligible natural site");
        let cell = record.position.floor().as_ivec3();
        assert_eq!(record.kind, kind);
        assert_eq!(Census::cell(record.position), home);
        if kind == Reedheron {
            assert!((-3..=3).any(|x| (-3..=3).any(|z| {
                let (surface, biome) =
                    generator.0.habitat_at(cell.x + x, cell.z + z);
                x * x + z * z <= 9
                    && biome == habitat
                    && surface.top() > surface.ground
            })));
        } else {
            assert_eq!(generator.0.biome(cell.x, cell.z), habitat);
        }
        println!(
            "seed={} {habitat:?} {key:?} {kind:?} feet={}",
            generator.config().seed,
            record.position
        );
    }
}

/// A hand-led heron switches gait in a real shallow cell and keeps its original leader.
#[test]
fn a_led_heron_wades_without_resetting_its_action_each_tick() {
    let mut world = lane("water[level=6]");
    world
        .run_system_once(|terrain: AnimalTerrain<'_, '_>| {
            let kind = AnimalKind::Reedheron;
            let r = record([0, 0], Vec3::new(0.5, 0., 0.5), kind);
            let mut animals = Animals::try_from(vec![r]).unwrap();
            let player = AnimalVisitor {
                id: 7,
                position: Vec3::new(5.5, 0., 0.5),
                hand: terrain.foods.diet(kind).first().copied(),
            };
            let mut starts = std::collections::BTreeSet::new();
            for tick in 1..=60 {
                animals.step(&terrain, &[player], tick);
                let life = &animals.active[&r.key()];
                if life.action == AnimalAction::Wade {
                    starts.insert(life.started);
                    assert_eq!(life.following(), Some(7));
                }
            }
            assert_eq!(starts.len(), 1);
            let life = &animals.active[&r.key()];
            assert!(life.position().x > 3.5);
            assert_eq!(life.action, AnimalAction::Follow);
        })
        .unwrap();
}

/// Adjacent steps must not turn the top of a closed, overhanging gate into a landing platform.
#[test]
fn raised_approach_cannot_walk_over_a_closed_gate() {
    let mut world = lane("oak_fence_gate[facing=east,open=false]");
    let stone = rules().blocks.0.state_by_name("stone").unwrap();
    for x in [1, 3] {
        edit(&mut world, IVec3::X * x, stone);
    }
    let (feet, _, _) = walk_lane(&mut world, AnimalKind::Sailbuck, 200);
    assert!(feet.x < 2., "crossed the closed gate at {feet}");
}

/// A roof built during a multi-tick woodland or shore survey invalidates the original ground.
#[test]
fn incomplete_probe_must_recheck_sky_before_birth() {
    let mut world = meadow(Biome::Meadow, 2);
    let generator = world.resource::<Generator>();
    let key = AnimalKey {
        home: [0, 0],
        slot: 0,
    };
    let point = IVec3::new(
        4 + (generator.0.animal_sample(key.home, 800) % 56) as i32,
        0,
        4 + (generator.0.animal_sample(key.home, 801) % 56) as i32,
    );
    let visitor = AnimalVisitor {
        id: 1,
        position: point.as_vec3() + Vec3::X * 20.,
        hand: None,
    };
    let mut probe = world
        .run_system_once(move |terrain: AnimalTerrain<'_, '_>| {
            let mut probe = Probe::default();
            assert!(
                probe
                    .advance(
                        key,
                        &terrain,
                        &[visitor],
                        1,
                        &mut WildlifeStats::default()
                    )
                    .is_none()
            );
            probe
        })
        .unwrap();
    edit(
        &mut world,
        point + IVec3::Y * 4,
        rules().blocks.0.state_by_name("stone").unwrap(),
    );
    world
        .run_system_once(move |terrain: AnimalTerrain<'_, '_>| {
            for tick in (3..18).step_by(2) {
                if let Some(birth) = probe.advance(
                    key,
                    &terrain,
                    &[visitor],
                    tick,
                    &mut WildlifeStats::default(),
                ) {
                    assert_ne!(
                        birth.position.floor().as_ivec3(),
                        point,
                        "spawned under a new roof"
                    );
                    break;
                }
            }
        })
        .unwrap();
}

/// Occlusion ties, a closer animal and the reach limit take precedence over aim tolerance.
#[test]
fn authoritative_body_selection_keeps_reach_and_occlusion() {
    let ray = voxel_physics::Ray {
        origin: Vec3::Y,
        dir: Vec3::NEG_Z,
    };
    let kind = AnimalKind::Sailbuck;
    let near = (1, kind, Vec3::NEG_Z * 2., 1);
    let far = (2, kind, Vec3::NEG_Z * 3., 2);
    let edge = -(Animal::bounds_at(kind, near.2).max.z + 0.08);
    assert_eq!(Animal::pick(ray, None, [far, near], 0.08), Some((1, None)));
    assert_eq!(Animal::pick(ray, Some(edge), [near], 0.08), None);
    assert_eq!(Animal::pick(ray, Some(1.), [near], 0.), None);
    let grazed_x = kind.size().x * 0.5 + 0.13;
    let grazed = (3, kind, Vec3::new(grazed_x, 0., -2.), 3);
    assert_eq!(Animal::pick(ray, None, [grazed], 0.), None);
    let (hit, correction) = Animal::pick(ray, None, [grazed], 0.08).unwrap();
    assert_eq!(hit, 3);
    let corrected = correction.expect("a tolerance-only witness");
    assert_eq!(Animal::pick(corrected, None, [grazed], 0.), Some((3, None)));
    // Neither a block tie nor a different body on the corrected line permits a debit.
    assert_eq!(Animal::pick(corrected, Some(1.), [grazed], 0.), None);
    assert_eq!(
        Animal::pick(corrected, None, [grazed, (5, kind, Vec3::NEG_Z, 5)], 0.),
        Some((5, None))
    );
    assert_eq!(
        Animal::pick(
            ray,
            None,
            [(4, kind, Vec3::new(grazed_x, 0., -4.12), 4)],
            0.08
        ),
        None
    );
}

/// Losing sight retains only the last observed destination, never a position behind a new wall.
#[test]
fn an_occluded_leader_expires_after_forty_five_ticks() {
    let mut world = meadow(Biome::Plains, 1);
    let kind = AnimalKind::Sailbuck;
    let r = record([0, 0], Vec3::new(0.5, 0., 0.5), kind);
    let holder = AnimalVisitor {
        id: 1,
        position: Vec3::new(5.5, 0., 0.5),
        hand: rules().animal_foods.diet(kind).first().copied(),
    };
    world.insert_resource(Animals::try_from(vec![r]).unwrap());
    world
        .run_system_once(
            move |terrain: AnimalTerrain<'_, '_>,
                  mut animals: ResMut<'_, Animals>| {
                for tick in 1..=7 {
                    animals.step(&terrain, &[holder], tick);
                }
                assert_eq!(
                    animals.active[&r.key()].following(),
                    Some(holder.id)
                );
            },
        )
        .unwrap();
    let wall = rules().blocks.0.state_by_name("stone").expect("stone");
    for z in -10..=10 {
        for y in 0..=2 {
            edit(&mut world, IVec3::new(3, y, z), wall);
        }
    }
    world
        .run_system_once(
            move |terrain: AnimalTerrain<'_, '_>,
                  mut animals: ResMut<'_, Animals>| {
                let mut hidden = holder;
                hidden.position.z += 3.;
                for tick in 8..=51 {
                    animals.step(&terrain, &[hidden], tick);
                    let animal = &animals.active[&r.key()];
                    assert_eq!(animal.following(), Some(holder.id));
                    assert_eq!(
                        animal.nav.goal,
                        Some(navigation::Goal::Land(holder.position))
                    );
                    assert!(animal.position().x < 3.);
                }
                animals.step(&terrain, &[hidden], 52);
                assert_eq!(animals.active[&r.key()].following(), None);
            },
        )
        .unwrap();
}

/// No amount of available regional space permits a fifth resident of the destination cell.
#[test]
fn a_rejected_cell_transfer_preserves_both_quotas() {
    let from = Vec3::new(-0.5, 0., 2.);
    let to = Vec3::new(0.5, 0., 2.);
    let mut census = Census::default();
    let moving = AnimalKey {
        home: [-1, 0],
        slot: 0,
    };
    assert!(census.admit(moving, from));
    for i in 0..4 {
        assert!(census.admit(
            AnimalKey {
                home: [i, 0],
                slot: 0
            },
            to
        ));
    }
    assert!(!census.transfer(moving, from, to));
    for i in 4..7 {
        assert!(census.admit(
            AnimalKey {
                home: [i, 0],
                slot: 0
            },
            from
        ));
    }
    assert!(!census.admit(
        AnimalKey {
            home: [8, 0],
            slot: 0
        },
        from
    ));
    assert!(!census.admit(
        AnimalKey {
            home: [9, 0],
            slot: 0
        },
        to
    ));
}

/// Disconnect settlement can run in the update immediately following the first cell crossing.
#[test]
fn leading_marks_a_crossing_before_the_next_fixed_tick() {
    let mut world = meadow(Biome::Plains, 1);
    let kind = AnimalKind::Sailbuck;
    let life = record([-1, 0], Vec3::new(-0.5, 0., 0.5), kind);
    let holder = AnimalVisitor {
        id: 5,
        position: Vec3::new(5.5, 0., 0.5),
        hand: rules().animal_foods.diet(kind).first().copied(),
    };
    world
        .run_system_once(move |terrain: AnimalTerrain<'_, '_>| {
            let mut animals = Animals::try_from(vec![life]).unwrap();
            for tick in 1..=20 {
                animals.step(&terrain, &[holder], tick);
                let animal = animals.active.get_mut(&life.key()).unwrap();
                if animal.position().x >= 0. {
                    animal.forget(holder.id, tick);
                    let saved = animals.snapshot().unwrap();
                    assert!(saved.first().expect("one crossing").retained);
                    return;
                }
            }
            panic!("animal never crossed the boundary");
        })
        .unwrap();
}

/// Exercise the same serialization, atomic publication and cold open as a server checkpoint.
fn round_trip(world: &mut World, label: &str) {
    use crate::{ItemNames, Level, WorldEntities, WorldSave};
    let dir = std::env::temp_dir()
        .join(format!("vh-animal-{label}-{}", std::process::id()));
    let level = Level::builder().name(label.into()).seed(7).build();
    let registry = &rules().blocks.0;
    world.init_resource::<Time<Fixed>>();
    world.insert_resource(rules().items.clone());
    let bytes = world
        .run_system_once(|entities: WorldEntities<'_, '_>| {
            entities
                .checkpoint_bytes(&ItemNames(&rules().items.0))
                .unwrap()
        })
        .unwrap();
    let mut save =
        WorldSave::create(dir.clone(), &level, Arc::clone(registry)).unwrap();
    save.commit_checkpoint(&level, &bytes, &BTreeMap::new())
        .unwrap();
    drop(save);
    let result = WorldSave::open(dir.clone(), Arc::clone(registry));
    // The test owns this new directory, including any staged links created during open.
    std::fs::remove_dir_all(dir).unwrap();
    world.insert_resource(
        result.expect("published population must be readable"),
    );
    world.insert_resource(Animals::default());
    world.run_system_once(WorldEntities::restore).unwrap();
    world.remove_resource::<WorldSave>();
}

/// The highest editable block cannot create feet in the layer above the world.
#[test]
fn ceiling_grass_never_publishes_an_unreadable_birth() {
    let mut world = meadow(Biome::Meadow, 2);
    let top = ChunkPos::MAX_Y * Chunk::SIZE - 1;
    let point = IVec3::new(10, top, 52);
    let grass = rules().blocks.0.state_by_name("veloren_grass").unwrap();
    edit(&mut world, point, grass);
    let visitor = AnimalVisitor {
        id: 1,
        position: point.as_vec3() + Vec3::X * 20.,
        hand: None,
    };
    world.init_resource::<Animals>();
    world
        .run_system_once(
            move |terrain: AnimalTerrain<'_, '_>,
                  mut animals: ResMut<'_, Animals>| {
                for tick in 1..=20 {
                    animals.step(&terrain, &[visitor], tick);
                }
            },
        )
        .unwrap();
    round_trip(&mut world, "ceiling-birth");
    assert_eq!(world.resource::<Animals>().dormant_count(), 0);
}

/// A sealed but valid small animal must stay parked instead of recovering onto the sky.
#[test]
fn blocked_ceiling_wake_cannot_escape_the_installed_world() {
    let mut world = meadow(Biome::Plains, 1);
    let top = ChunkPos::MAX_Y * Chunk::SIZE - 1;
    let position = Vec3::new(8.5, top as f32, 8.5);
    let life = record([0, 0], position, AnimalKind::Hazelcurl);
    let stone = rules().blocks.0.state_by_name("stone").unwrap();
    for x in 4..=12 {
        for z in 4..=12 {
            for y in top - 2..=top {
                edit(&mut world, IVec3::new(x, y, z), stone);
            }
        }
    }
    world.insert_resource(Animals::try_from(vec![life]).unwrap());
    world
        .run_system_once(
            move |terrain: AnimalTerrain<'_, '_>,
                  mut animals: ResMut<'_, Animals>| {
                let visitor = AnimalVisitor {
                    id: 1,
                    position: position + Vec3::X * 10.,
                    hand: None,
                };
                for tick in 1..=90 {
                    animals.step(&terrain, &[visitor], tick);
                }
            },
        )
        .unwrap();
    round_trip(&mut world, "ceiling-recovery");
    let animals = world.resource::<Animals>();
    assert_eq!(animals.dormant[&life.key()].position, position);
}

/// Preserve the newest ordinary lives during startup, including a second save before installation.
#[test]
fn startup_preserves_active_keys_and_the_real_eviction_order() {
    let mut world = meadow(Biome::Plains, 1);
    let local = record([-1, 0], Vec3::new(-1.5, 0., 0.5), AnimalKind::Sailbuck);
    let mut animals = Animals::default();
    // Reverse the distant keys to make birth order observably different from recency.
    for n in (1..=256).rev() {
        let parked =
            record([n, 1], Vec3::X * (64 * n) as f32, AnimalKind::Hazelcurl);
        assert!(animals.census.admit(parked.key(), parked.position));
        animals.active.insert(
            parked.key(),
            Animal::builder().record(parked).started(0).build(),
        );
        animals.park(parked.key());
    }
    assert!(animals.census.admit(local.key(), local.position));
    animals.active.insert(
        local.key(),
        Animal::builder().record(local).started(0).build(),
    );
    world.insert_resource(animals);
    round_trip(&mut world, "cache");
    let pos = ChunkPos::from_world(local.position.floor().as_ivec3()).0;
    let chunk = world.resource_mut::<ChunkMap>().0.remove(&pos).unwrap();
    let visitor = AnimalVisitor {
        id: 4,
        position: Vec3::X * 10.,
        hand: None,
    };
    world
        .run_system_once(
            move |terrain: AnimalTerrain<'_, '_>,
                  mut animals: ResMut<'_, Animals>| {
                for tick in 1..=180 {
                    animals.step(&terrain, &[], tick);
                }
                for tick in 181..=200 {
                    animals.step(&terrain, &[visitor], tick);
                }
                assert!(animals.dormant.contains_key(&local.key()));
                assert_eq!(animals.dormant_count(), 257);
            },
        )
        .unwrap();
    round_trip(&mut world, "cache-again");
    world.resource_mut::<ChunkMap>().0.insert(pos, chunk);
    world
        .run_system_once(
            move |terrain: AnimalTerrain<'_, '_>,
                  mut animals: ResMut<'_, Animals>| {
                animals.step(&terrain, &[visitor], 201);
                assert!(animals.active.contains_key(&local.key()));
                for tick in 202..=351 {
                    animals.step(&terrain, &[], tick);
                }
                assert_eq!(animals.dormant_count(), 256);
                assert!(animals.dormant.contains_key(&local.key()));
                assert!(!animals.dormant.contains_key(&AnimalKey {
                    home: [256, 1],
                    slot: 0
                }));
                assert_eq!(animals.recent.front().unwrap().home, [255, 1]);
            },
        )
        .unwrap();
}

/// A pre-existing suspended rock roof is not a forest floor, even beside a real woodland post.
#[test]
fn woodland_birth_requires_supported_ground_before_survey() {
    for thickness in [1, 4, 0] {
        let mut world = meadow(Biome::Forest, 2);
        let key = AnimalKey {
            home: [0, 0],
            slot: 0,
        };
        let generator = world.resource::<Generator>();
        let point = IVec3::new(
            4 + (generator.0.animal_sample(key.home, 800) % 56) as i32,
            0,
            4 + (generator.0.animal_sample(key.home, 801) % 56) as i32,
        );
        let registry = &rules().blocks.0;
        let log = registry.default_state(
            registry
                .block_by_id(
                    &generator
                        .config()
                        .blocks
                        .woodland
                        .values()
                        .next()
                        .unwrap()
                        .log,
                )
                .unwrap(),
        );
        if thickness != 0 {
            let stone = registry.state_by_name("veloren_rock").unwrap();
            for x in -2..=2 {
                for z in -2..=2 {
                    // Persisted edits can have a zero revision after reinstallation.
                    for y in 4..4 + thickness {
                        edit(&mut world, point + IVec3::new(x, y, z), stone);
                    }
                }
            }
        }
        for y in 0..=6 {
            edit(&mut world, point + IVec3::new(1, y, 0), log);
        }
        if thickness == 4 {
            let owner = ChunkPos::from_world(point + IVec3::Y * 4).0;
            let entity = world.resource::<ChunkMap>().0[&owner];
            world
                .entity_mut(entity)
                .insert((crate::Edited, ChunkRevision(0)));
        }
        world
            .run_system_once(move |terrain: AnimalTerrain<'_, '_>| {
                let visitor = AnimalVisitor {
                    id: 2,
                    position: point.as_vec3() + Vec3::X * 20.,
                    hand: None,
                };
                let mut probe = Probe::default();
                let mut found = None;
                for tick in 1..=80 {
                    if probe.retry > tick {
                        continue;
                    }
                    let mut stats = WildlifeStats::default();
                    if let Some(birth) = probe.advance(
                        key,
                        &terrain,
                        &[visitor],
                        tick,
                        &mut stats,
                    ) {
                        found = Some(birth);
                        break;
                    }
                    assert!(stats.probe_reads <= 4096);
                }
                if thickness != 0 {
                    assert!(
                        !found.is_some_and(|r| r.position.floor().as_ivec3()
                            == point + IVec3::Y * (4 + thickness)),
                        "roof birth {found:?}"
                    );
                } else {
                    let animal = found.unwrap();
                    assert_eq!(animal.kind, AnimalKind::Hazelcurl);
                    assert_eq!(animal.position.floor().as_ivec3(), point);
                }
            })
            .unwrap();
    }
}

/// Replanning must not extend the same axial leg until a diagonally walking holder escapes.
#[test]
fn walking_leads_hold_along_diagonal_and_oblique_corridors() {
    let mut world = meadow(Biome::Plains, 4);
    world
        .run_system_once(|terrain: AnimalTerrain<'_, '_>| {
            for kind in AnimalKind::ALL {
                for heading in [
                    Vec3::new(1., 0., 1.),
                    Vec3::new(-2., 0., 1.),
                    Vec3::new(1., 0., -3.),
                ] {
                    let direction = heading.normalize();
                    let start = Vec3::new(-3.5, 0., 0.5);
                    let life = record([-1, 0], start, kind);
                    let mut animals = Animals::try_from(vec![life]).unwrap();
                    let mut visitor = AnimalVisitor {
                        id: 5,
                        position: start + direction * 3.,
                        hand: terrain.foods.diet(kind).first().copied(),
                    };
                    for tick in 1..=460 {
                        if tick > 10 {
                            visitor.position += direction * (4.3 / 30.);
                        }
                        let old = animals
                            .active
                            .get(&life.key())
                            .map_or(start, Animal::position);
                        animals.step(&terrain, &[visitor], tick);
                        let live = &animals.active[&life.key()];
                        assert!(
                            old.distance(live.position()) <= 4.8 / 30. + 0.001
                        );
                        if tick >= 6 {
                            assert_eq!(
                                live.following(),
                                Some(5),
                                "{kind:?} {heading} tick {tick}, gap {}",
                                live.position().distance(visitor.position)
                            );
                        }
                    }
                    assert!(
                        animals.active[&life.key()]
                            .position()
                            .distance(visitor.position)
                            < 9.
                    );
                }
            }
        })
        .unwrap();
}

/// An in-progress lead has no owner after either an autosave or an immediate unload.
#[test]
fn qualifying_lead_saves_its_refuge_without_releasing_the_live_leader() {
    let mut world = meadow(Biome::Plains, 3);
    world
        .run_system_once(|terrain: AnimalTerrain<'_, '_>| {
            let kind = AnimalKind::Sailbuck;
            let start = Vec3::new(-3.5, 0., 0.5);
            let life = record([-1, 0], start, kind);
            let mut animals = Animals::try_from(vec![life]).unwrap();
            let mut holder = AnimalVisitor {
                id: 2,
                position: start + Vec3::X * 3.,
                hand: terrain.foods.diet(kind).first().copied(),
            };
            for tick in 1..=530 {
                if (11..=460).contains(&tick) {
                    holder.position.x += 4.3 / 30.;
                }
                if tick == 9 {
                    // A different valid item in another slot still displays suitable food.
                    holder.hand = Some(terrain.foods.diet(kind)[1]);
                }
                animals.step(&terrain, &[holder], tick);
                if tick >= 6 {
                    assert_eq!(
                        animals.active[&life.key()].following(),
                        Some(2)
                    );
                }
            }
            let feet = animals.active[&life.key()].position();
            assert!(feet.x > 60.);
            let saved = animals.snapshot().unwrap();
            assert!(saved[0].roam_center.distance(feet) < 0.01);
            assert_eq!(animals.active[&life.key()].following(), Some(2));
            animals.park(life.key());
            assert!(
                animals.dormant[&life.key()].roam_center.distance(feet) < 0.01
            );
            let mut restored = Animals::try_from(saved).unwrap();
            holder.hand = None;
            holder.position += Vec3::X * 20.;
            restored.step(&terrain, &[holder], 531);
            assert_eq!(restored.active[&life.key()].following(), None);
            assert!(
                restored.active[&life.key()]
                    .record
                    .roam_center
                    .distance(feet)
                    < 0.01
            );
        })
        .unwrap();
}

/// A geometrically valid route through a full cell does not restart the lead timeout.
#[test]
fn full_cell_releases_the_lead_unless_a_slot_really_opens() {
    let mut world = meadow(Biome::Plains, 1);
    world
        .run_system_once(|terrain: AnimalTerrain<'_, '_>| {
            for opens in [false, true] {
                let kind = AnimalKind::Sailbuck;
                let life = record([-1, 0], Vec3::new(-0.5, 0., 0.5), kind);
                let mut records = vec![life];
                for n in 0..4 {
                    records.push(record(
                        [n, 1],
                        Vec3::new(61.5, 0., 60.5 + n as f32),
                        kind,
                    ));
                }
                let mut animals = Animals::try_from(records).unwrap();
                let holder = AnimalVisitor {
                    id: 7,
                    position: Vec3::new(5.5, 0., 0.5),
                    hand: terrain.foods.diet(kind).first().copied(),
                };
                let mut first_failure = None;
                for tick in 1..=120 {
                    if opens && tick == 50 {
                        let neighbor = AnimalKey {
                            home: [0, 1],
                            slot: 0,
                        };
                        let parked =
                            animals.dormant.get_mut(&neighbor).unwrap();
                        let next = parked.position + Vec3::X * 5.;
                        assert!(animals.census.transfer(
                            neighbor,
                            parked.position,
                            next
                        ));
                        parked.position = next;
                    }
                    animals.step(&terrain, &[holder], tick);
                    let live = &animals.active[&life.key()];
                    first_failure = first_failure.or(live.nav.failed_since);
                    if !opens && let Some(since) = first_failure {
                        assert!(live.position().x < 0.);
                        assert_eq!(
                            live.following().is_some(),
                            tick < since + 90,
                            "tick {tick} first refusal {since}"
                        );
                    }
                }
                assert!(first_failure.is_some());
                let live = &animals.active[&life.key()];
                assert_eq!(live.following().is_some(), opens);
                if opens {
                    assert!(live.position().x > 3.);
                    assert_eq!(live.nav.failed_since, None);
                }
            }
        })
        .unwrap();
}

/// Conservative stamp halos must clip at both boundaries without inventing missing support.
#[test]
fn legal_high_and_low_platforms_allow_walking() {
    for y in [
        ChunkPos::MAX_Y * Chunk::SIZE - 9,
        ChunkPos::MIN_Y * Chunk::SIZE + 1,
    ] {
        let mut world = meadow(Biome::Plains, 1);
        let stone = rules().blocks.0.state_by_name("stone").unwrap();
        for x in 0..8 {
            for z in 0..3 {
                edit(&mut world, IVec3::new(x, y - 1, z), stone);
                for dy in 0..4 {
                    edit(&mut world, IVec3::new(x, y + dy, z), BlockId::AIR);
                }
            }
        }
        world
            .run_system_once(move |terrain: AnimalTerrain<'_, '_>| {
                let kind = AnimalKind::Sailbuck;
                let life = record([0, 0], Vec3::new(0.5, y as f32, 1.5), kind);
                let mut animals = Animals::try_from(vec![life]).unwrap();
                let visitor = AnimalVisitor {
                    id: 4,
                    position: life.position + Vec3::X * 6.,
                    hand: terrain.foods.diet(kind).first().copied(),
                };
                for tick in 1..=90 {
                    animals.step(&terrain, &[visitor], tick);
                }
                let feet = animals.active[&life.key()].position();
                assert!(
                    feet.x > 4. && (feet.y - y as f32).abs() < 0.01,
                    "{feet}"
                );
            })
            .unwrap();
    }
}

/// In-memory corruption must fail before an autosave can enqueue any entity bytes.
#[test]
fn an_invalid_refuge_cannot_leave_the_snapshot_boundary() {
    let mut world = meadow(Biome::Plains, 0);
    let life = record([0, 0], Vec3::new(0.5, 0., 0.5), AnimalKind::Sailbuck);
    let mut animals = Animals::try_from(vec![life]).unwrap();
    animals.dormant.get_mut(&life.key()).unwrap().last_safe.y = 3584.;
    world.insert_resource(animals);
    world.init_resource::<Time<Fixed>>();
    world
        .run_system_once(|entities: crate::WorldEntities<'_, '_>| {
            entities
                .checkpoint_bytes(&crate::ItemNames(&rules().items.0))
                .expect_err("invalid refuge cannot be queued");
        })
        .unwrap();
}

/// Refuse invalid ranks, retained cache entries and more simultaneous ordinary lives than fit.
#[test]
fn checkpoint_recency_is_a_bounded_permutation_of_parked_lives() {
    let mut a = record([0, 0], Vec3::ZERO, AnimalKind::Sailbuck);
    let mut b = record([1, 0], Vec3::X * 70., AnimalKind::Hazelcurl);
    a.parked_order = Some(0);
    b.parked_order = Some(0);
    assert!(Animals::try_from(vec![a, b]).is_err());
    b.parked_order = Some(2);
    assert!(Animals::try_from(vec![a, b]).is_err());
    b.parked_order = Some(1);
    b.retained = true;
    assert!(Animals::try_from(vec![a, b]).is_err());
    let active: Vec<_> = (0..129)
        .map(|x| {
            record([x, 0], Vec3::X * (64 * x) as f32, AnimalKind::Sailbuck)
        })
        .collect();
    assert!(Animals::try_from(active).is_err());
}

/// A direct lead cannot cut a solid corner, a missing floor or a wet cell on its diagonal.
#[test]
fn diagonal_shortcuts_require_the_entire_supported_corridor_and_live_revisions()
{
    let kind = AnimalKind::Sailbuck;
    let from = Vec3::new(0.5, 0., 0.5);
    let to = Vec3::new(5.5, 0., 5.5);
    let check = move |terrain: AnimalTerrain<'_, '_>| {
        let mut stats = WildlifeStats::default();
        let travel = navigation::Travel {
            view: crate::ReadVoxels::view(&terrain.reader),
            kind,
            speed: 3.6,
        };
        let pass = travel.corridor(&terrain, from, to, &mut stats);
        assert!(stats.neighbors > 0 && stats.neighbors <= 1024);
        pass
    };
    let mut world = meadow(Biome::Plains, 1);
    assert!(world.run_system_once(check).unwrap());
    for (at, name) in [
        (IVec3::new(1, 0, 2), "stone"),
        (IVec3::new(2, 1, 2), "stone"),
        (IVec3::new(2, 0, 2), "water"),
        (
            IVec3::new(1, 0, 2),
            "oak_fence_gate[facing=east,open=false]",
        ),
    ] {
        edit(
            &mut world,
            at,
            rules().blocks.0.state_by_name(name).unwrap(),
        );
        assert!(
            !world.run_system_once(check).unwrap(),
            "shortcut through {name} at {at}"
        );
        edit(&mut world, at, BlockId::AIR);
    }
    let life = record([0, 0], from, kind);
    world.insert_resource(Animals::try_from(vec![life]).unwrap());
    world
        .run_system_once(
            move |terrain: AnimalTerrain<'_, '_>,
                  mut animals: ResMut<'_, Animals>| {
                let player = AnimalVisitor {
                    id: 4,
                    position: to,
                    hand: terrain.foods.diet(kind).first().copied(),
                };
                for tick in 1..=6 {
                    animals.step(&terrain, &[player], tick);
                }
                let animal = animals.active.get_mut(&life.key()).unwrap();
                assert!(
                    animal
                        .nav
                        .waypoint(&terrain, animal.position(), 6)
                        .is_some_and(|(_, direct)| direct)
                );
            },
        )
        .unwrap();
    edit(&mut world, IVec3::new(2, -1, 2), BlockId::AIR);
    assert!(!world.run_system_once(check).unwrap());
    world
        .run_system_once(
            move |terrain: AnimalTerrain<'_, '_>,
                  mut animals: ResMut<'_, Animals>| {
                let animal = animals.active.get_mut(&life.key()).unwrap();
                assert!(
                    animal
                        .nav
                        .waypoint(&terrain, animal.position(), 7)
                        .is_none()
                );
            },
        )
        .unwrap();
}

/// Returning from the bottom boundary must not carry the rejected fall into replication.
#[test]
fn world_floor_recovery_stops_at_the_verified_refuge() {
    let mut world = meadow(Biome::Plains, 0);
    let bottom = ChunkPos::MIN_Y * Chunk::SIZE;
    for x in 2..=4 {
        for y in bottom..bottom + 4 {
            if x == 4 && y == bottom {
                continue;
            }
            edit(&mut world, IVec3::new(x, y, 2), BlockId::AIR);
        }
    }
    world
        .run_system_once(move |terrain: AnimalTerrain<'_, '_>| {
            let safe = Vec3::new(4.5, bottom as f32 + 1., 2.5);
            let mut falling = record([0, 0], safe, AnimalKind::Sailbuck);
            falling.position = Vec3::new(2.5, bottom as f32 + 0.05, 2.5);
            let mut animals = Animals::default();
            let key = falling.key();
            assert!(animals.census.admit(key, falling.position));
            animals.active.insert(
                key,
                Animal::builder()
                    .record(falling)
                    .started(1)
                    .velocity(Vec3::NEG_Y * 15.)
                    .build(),
            );
            animals.advance(&terrain, &[], 2);
            let animal = &animals.active[&key];
            assert_eq!(animal.position(), safe);
            assert_eq!(animal.velocity, Vec3::ZERO);
        })
        .unwrap();
}

/// A finite but unregistered transfer can violate disk capacity just like a bad coordinate.
#[test]
fn a_snapshot_cannot_publish_a_transfer_that_bypassed_the_census() {
    let mut records = Vec::new();
    for n in 0..5 {
        let mut life =
            record([n, 0], Vec3::X * (64 * n) as f32, AnimalKind::Sailbuck);
        life.retained = true;
        records.push(life);
    }
    let mut animals = Animals::try_from(records).unwrap();
    for n in 1..5 {
        let key = AnimalKey {
            home: [n, 0],
            slot: 0,
        };
        animals.dormant.get_mut(&key).unwrap().position = Vec3::X * n as f32;
    }
    animals
        .snapshot()
        .expect_err("five lives in the same current habitat");
}
