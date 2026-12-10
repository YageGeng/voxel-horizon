use super::*;
use crate::hydrology::tests as fixture;
use glam::IVec3;
use voxel_chunk::ChunkPos;

/// An exposed low bank blocks every bend at the closest shore, but the opposite coast can drain the same catchment.
#[test]
fn blocked_first_sea_outlet_uses_the_next_feasible_shore() {
    let raw = |(x, _): Point| {
        if x <= -9 || x >= 424 {
            Landform::builder()
                .height(46)
                .water(Some((WaterBody::Ocean, 48)))
                .build()
        } else {
            Landform::dry(match x {
                -8..=-1 => 40,
                0..=31 => 48,
                _ => 50,
            })
        }
    };
    let nodes = (-1..=13)
        .map(|x| {
            let anchor = (32 * x + 16, 16);
            (
                (x, 0),
                Node {
                    anchor,
                    land: raw(anchor),
                },
            )
        })
        .collect();
    let mut planner = Planner::builder()
        .seed(17)
        .sea(48)
        .perched(false)
        .raw(raw)
        .nodes(nodes)
        .samples(HashMap::new())
        .build();
    let mut basin = Basin::default();
    planner.populate(&mut basin);
    basin.connect_outlets();
    let mut mouth = raw((423, 16));
    basin.apply(423, 16, &mut mouth);
    assert_eq!(mouth.water, Some((WaterBody::River, 48)));
    assert!(
        basin.tile(-9, 16).is_none(),
        "the rejected outlet published its footprint"
    );
}

/// The bundled seed must retain a genuinely elevated inland lake with a wet tributary.
#[test]
fn bundled_highlands_have_a_fed_perched_lake() {
    let (g, _) = fixture::generator_with_seed(fixture::REFERENCE_SEED);
    for x in -2..=2 {
        for z in -2..=2 {
            let basin = Basin::build(&g, (x, z));
            let high=basin.tiles.values().any(|tile| tile.0.iter().any(|mark| matches!(mark,Mark::Wet(WaterBody::Lake,level,_) if *level>48)));
            let fed = basin.tiles.values().any(|tile| {
                tile.0.iter().any(|mark| {
                    matches!(mark, Mark::Wet(WaterBody::River, _, _))
                })
            });
            if high && fed {
                return;
            }
        }
    }
    panic!("the bundled watersheds contain no fed lake above sea level");
}

/// Follows the known upstream and downstream arms through face-connected generated water blocks.
#[test]
fn bundled_confluences_reach_their_lake_and_ocean_in_world_blocks() {
    let (g, registry) = fixture::generator_with_seed(fixture::REFERENCE_SEED);
    let water =
        registry.default_state(registry.block_by_name("water").unwrap());
    let mut world = fixture::World::from(&g);
    let river_mouth = [
        (309, -2807),
        (342, -2769),
        (340, -2735),
        (336, -2702),
        (306, -2673),
        (338, -2636),
        (334, -2606),
        (327, -2600),
    ];
    let lake_inlet = [(5329, 2801), (5328, 2770), (5364, 2738)];
    let routes: &[&[Point]] = &[
        &[
            (399, -2954),
            (370, -2957),
            (334, -2932),
            (339, -2894),
            (301, -2869),
            (310, -2836),
            (309, -2807),
        ],
        &[(400, -2830), (366, -2827), (336, -2835), (309, -2807)],
        &river_mouth,
        &[
            (5268, 2680),
            (5269, 2703),
            (5264, 2729),
            (5263, 2775),
            (5296, 2771),
            (5329, 2801),
        ],
        &[(5355, 2834), (5329, 2801)],
        &lake_inlet,
    ];
    for &route in routes {
        for pair in route.windows(2) {
            let [a, b] = *pair else { unreachable!() };
            let mut queue = std::collections::VecDeque::from([a]);
            let mut seen = BTreeSet::from([a]);
            while let Some(p) = queue.pop_front() {
                if p == b {
                    break;
                }
                let level = g.water_at(p.0, p.1).expect("wet route anchor").1;
                assert_eq!(world.block(IVec3::new(p.0, level, p.1)), water);
                for (dx, dz) in NEIGHBORS {
                    let q = (p.0 + dx, p.1 + dz);
                    if q.0 < a.0.min(b.0) - 7
                        || q.0 > a.0.max(b.0) + 7
                        || q.1 < a.1.min(b.1) - 7
                        || q.1 > a.1.max(b.1) + 7
                        || seen.contains(&q)
                    {
                        continue;
                    }
                    let Some((_, next)) = g.water_at(q.0, q.1) else {
                        assert!(
                            g.surface_height(q.0, q.1) >= level,
                            "low dry bank at {q:?} next to {p:?} at {level}"
                        );
                        continue;
                    };
                    // The lower surface block itself must have a wet face on both sides of the step.
                    if next <= level
                        && world.block(IVec3::new(p.0, next, p.1)) == water
                        && world.block(IVec3::new(q.0, next, q.1)) == water
                    {
                        seen.insert(q);
                        queue.push_back(q);
                    }
                }
            }
            assert!(
                seen.contains(&b),
                "no continuous descending water from {a:?} to {b:?}"
            );
        }
    }
    assert_eq!(g.water_at(327, -2600), Some((WaterBody::Ocean, 48)));
    assert_eq!(g.water_at(5364, 2738), Some((WaterBody::Lake, 60)));
    // Walk the full lake perimeter, including the inlet, on the same generated block palette.
    let mut lake = vec![(5364, 2738)];
    let mut seen = BTreeSet::from([(5364, 2738)]);
    while let Some((x, z)) = lake.pop() {
        assert_eq!(world.block(IVec3::new(x, 60, z)), water);
        for (dx, dz) in NEIGHBORS {
            let q = (x + dx, z + dz);
            match g.water_at(q.0, q.1) {
                Some((WaterBody::Lake, 60)) if seen.insert(q) => lake.push(q),
                Some((WaterBody::Lake | WaterBody::River, 60)) => {},
                None => {
                    assert!(g.surface_height(q.0, q.1) >= 60);
                },
                other => {
                    panic!("uncontained lake perimeter at {q:?}: {other:?}")
                },
            }
        }
    }
}

/// A low bank constrains a proposed channel and an impassable corridor is removed above the fixed outlet.
#[test]
fn low_bank_lowers_a_reach_and_rejects_it_above_a_fixed_outlet() {
    let raw =
        |p: Point| Landform::dry(if (8..=24).contains(&p.0) { 55 } else { 60 });
    let mut planner = Planner::new(17, (0, 0), 48, raw);
    let curve = Channel::direct((0, 0), (32, 0));
    let mut reach = planner.reach(Footprint::channel(curve, 3, 0), 32);
    reach.refresh_banks(&mut planner, &HashMap::new());
    assert_eq!(reach.banks.iter().min(), Some(&55));
    let water = reach.profile(60, 48, 3);
    assert!(water[8..=24].iter().all(|&level| level <= 55));
    assert!(water.windows(2).all(|w| w[0] >= w[1] && w[0] - w[1] <= 1));
}

/// Four world edges and four corners clip every connected graph and its terminal before planning.
#[test]
fn clipped_edge_rivers_drain_to_an_in_bounds_lake() {
    let raw = |_: Point| Landform::dry(70);
    for p in [
        (i32::MIN, 0),
        (i32::MAX, 0),
        (0, i32::MIN),
        (0, i32::MAX),
        (i32::MIN, i32::MIN),
        (i32::MAX, i32::MAX),
        (i32::MIN, i32::MAX),
        (i32::MAX, i32::MIN),
    ] {
        let owner = Basin::owner(17, p.0, p.1);
        let basin = Basin::plan(17, owner, Some(48), raw);
        let mut sources = Vec::new();
        let mut sinks = BTreeSet::new();
        for (&tile, stamps) in &basin.tiles {
            let origin = ChunkPos(IVec3::new(tile.0, 0, tile.1));
            assert!(origin.in_world());
            assert_eq!(
                Basin::owner(17, origin.origin().x, origin.origin().z),
                owner
            );
            for (i, stamp) in stamps.0.iter().enumerate() {
                let q = (
                    tile.0 * 32 + (i % 32) as i32,
                    tile.1 * 32 + (i / 32) as i32,
                );
                match stamp {
                    Mark::Wet(WaterBody::Lake, ..) => {
                        sinks.insert(q);
                    },
                    Mark::Wet(WaterBody::River, ..) => sources.push(q),
                    _ => {},
                }
            }
        }
        // A severely clipped remnant without room for a lake cannot publish any upstream river.
        if sinks.is_empty() {
            assert!(sources.is_empty());
            continue;
        }
        assert!(
            !sources.is_empty(),
            "no upstream river reaching edge lake {p:?}"
        );
        let sink = *sinks.first().unwrap();
        let mut queue = vec![sink];
        let mut seen = BTreeSet::from([sink]);
        while let Some(q) = queue.pop() {
            for d in NEIGHBORS {
                let (Some(x), Some(z)) =
                    (q.0.checked_add(d.0), q.1.checked_add(d.1))
                else {
                    continue;
                };
                let mut land = raw((x, z));
                basin.apply(x, z, &mut land);
                if land.water.is_some() && seen.insert((x, z)) {
                    queue.push((x, z));
                }
            }
        }
        assert!(
            sources.iter().all(|s| seen.contains(s)),
            "isolated water near {p:?}"
        );
    }
}

/// Actual rivers in the world's outermost watersheds reach real lake or sea water blocks.
#[test]
fn bundled_edge_rivers_reach_generated_terminal_water() {
    let (g, registry) = fixture::generator_with_seed(fixture::REFERENCE_SEED);
    let water =
        registry.default_state(registry.block_by_name("water").unwrap());
    let mut world = fixture::World::from(&g);
    for (origin, along) in [
        ((i32::MIN, 0), (0, 1)),
        ((i32::MAX, 0), (0, 1)),
        ((0, i32::MIN), (1, 0)),
        ((0, i32::MAX), (1, 0)),
        ((i32::MIN, i32::MIN), (0, 1)),
        ((i32::MAX, i32::MAX), (0, -1)),
        ((i32::MIN, i32::MAX), (0, -1)),
        ((i32::MAX, i32::MIN), (0, 1)),
    ] {
        // An individual clipped sliver may be dry or open ocean; search along this world edge for a river.
        let mut source = None;
        for step in 0..12 {
            let pos = (
                origin.0 + along.0 * step * 512,
                origin.1 + along.1 * step * 512,
            );
            let basin =
                Basin::build(&g, Basin::owner(g.config().seed, pos.0, pos.1));
            source = basin
                .tiles
                .iter()
                .flat_map(|(&(cx, cz), tile)| {
                    tile.0.iter().enumerate().filter_map(move |(i, mark)| {
                        matches!(mark, Mark::Wet(WaterBody::River, ..))
                            .then_some((
                                cx * 32 + (i % 32) as i32,
                                cz * 32 + (i / 32) as i32,
                            ))
                    })
                })
                .min()
                .filter(|p| {
                    g.water_at(p.0, p.1)
                        .is_some_and(|(k, _)| k == WaterBody::River)
                });
            if source.is_some() {
                break;
            }
        }
        let source = source.expect("no generated river in edge sample");
        let mut frontier = vec![source];
        let mut seen = BTreeSet::from([source]);
        let mut reached = false;
        while let Some(p) = frontier.pop() {
            let (body, level) = g.water_at(p.0, p.1).unwrap();
            assert_eq!(world.block(IVec3::new(p.0, level, p.1)), water);
            if body != WaterBody::River {
                reached = true;
                break;
            }
            for (dx, dz) in NEIGHBORS {
                let (Some(x), Some(z)) =
                    (p.0.checked_add(dx), p.1.checked_add(dz))
                else {
                    continue;
                };
                if seen.contains(&(x, z)) {
                    continue;
                }
                if let Some((_, next)) = g.water_at(x, z)
                    && next <= level
                    && world.block(IVec3::new(p.0, next, p.1)) == water
                    && world.block(IVec3::new(x, next, z)) == water
                {
                    seen.insert((x, z));
                    frontier.push((x, z));
                }
            }
        }
        assert!(
            reached,
            "edge river at {source:?} failed to reach its outlet near {origin:?}"
        );
    }
}

/// Checks that drainage can cross diagonal valleys and does not cut most beds deep beneath the original terrain.
#[test]
fn channels_follow_diagonal_valleys_and_limit_bed_incision() {
    let (g, _) = fixture::generator_with_seed(fixture::REFERENCE_SEED);
    let mut cuts = Vec::new();
    let mut diagonal = 0;
    let mut links = 0;
    for owner in [(2, -1), (-2, 0), (9, 8), (0, 0), (1, 1)] {
        let mut planner =
            Planner::new(g.config().seed, owner, 48, g.raw_sampler());
        let component = planner
            .nodes
            .iter()
            .filter(|(_, n)| n.land.water.is_none())
            .map(|(&k, _)| k)
            .collect::<Vec<_>>();
        let Some(outlet) = planner.outlets(&component).into_iter().next()
        else {
            continue;
        };
        for (a, b) in planner.tree(outlet.root, outlet.level) {
            if a != b {
                links += 1;
                diagonal += usize::from(a.0 != b.0 && a.1 != b.1);
            }
        }
        let mut basin = Basin::default();
        planner.drain(&mut basin, &outlet);
        for (&(cx, cz), tile) in &basin.tiles {
            for (i, mark) in tile.0.iter().enumerate() {
                if let Mark::Wet(WaterBody::River, level, depth) = mark {
                    let p =
                        (cx * 32 + (i % 32) as i32, cz * 32 + (i / 32) as i32);
                    let raw = g.raw_landform(p.0, p.1);
                    if raw.water.is_none() {
                        cuts.push(
                            raw.height - i32::from(*level) + i32::from(*depth),
                        );
                    }
                }
            }
        }
    }
    cuts.sort_unstable();
    let p95 = cuts[cuts.len() * 95 / 100];
    println!(
        "river samples {} diagonal {diagonal}/{links} bed incision median {} P95 {p95} maximum {}",
        cuts.len(),
        cuts[cuts.len() / 2],
        cuts.last().unwrap()
    );
    assert!(
        diagonal * 5 > links,
        "channels still follow the cardinal grid"
    );
    assert!(
        p95 <= 15,
        "most river beds must follow the original valley floor"
    );
}

/// A submerged column shared with a lake is not an exposed bank of the incoming reach.
#[test]
fn inlet_uses_the_outside_of_the_combined_wet_footprint() {
    let raw = |p: Point| Landform::dry(if p == (4, 0) { 40 } else { 70 });
    let mut planner = Planner::new(17, (0, 0), 48, raw);
    let lake = Footprint::lake((0, 0), 17);
    let mut mask = HashMap::new();
    lake.wet(|p, _, _| {
        mask.insert(p, 1);
    });
    let curve = Channel::direct((-32, 0), (0, 0));
    let channel = Footprint::channel(curve, 3, 0);
    let mut bounded = planner.reach(channel, 32);
    bounded.refresh_banks(&mut planner, &mask);
    assert!(bounded.banks.iter().all(|&h| h >= 68));
    assert_eq!(bounded.profile(68, 68, 27), vec![68; 33]);
}

/// Every published river column can drain to its terminal using touching water faces without an uphill step.
#[test]
fn complete_river_networks_drain_without_climbing() {
    for seed in [fixture::REFERENCE_SEED, 17, -3092] {
        let (g, _) = fixture::generator_with_seed(seed);
        let raw = g.raw_sampler();
        for owner in
            [(0, 0), (1, 1), (2, -1), (-2, 0), (9, 8), (10, 5), (0, -6)]
        {
            let basin = Basin::build(&g, owner);
            let mut rivers = HashMap::new();
            let mut frontier = Vec::new();
            for (&(cx, cz), tile) in &basin.tiles {
                for (i, mark) in tile.0.iter().enumerate() {
                    if matches!(mark, Mark::Natural | Mark::Shore) {
                        continue;
                    }
                    let p =
                        (cx * 32 + (i % 32) as i32, cz * 32 + (i / 32) as i32);
                    let mut land = raw(p);
                    tile.apply(p.0, p.1, &mut land);
                    let Some((body, level)) = land.water else {
                        continue;
                    };
                    if body == WaterBody::River {
                        let bed =
                            land.cave.map_or(land.height, |c| i32::from(c.bed));
                        rivers.insert(p, (bed, level));
                        for (dx, dz) in NEIGHBORS {
                            let q = (p.0 + dx, p.1 + dz);
                            if let Some((WaterBody::Ocean, sea)) = raw(q).water
                            {
                                frontier.push((q, sea));
                            }
                        }
                    } else {
                        frontier.push((p, level));
                    }
                }
            }
            while let Some((p, downstream)) = frontier.pop() {
                for (dx, dz) in NEIGHBORS {
                    let q = (p.0 + dx, p.1 + dz);
                    if let Some(&(bed, level)) = rivers.get(&q)
                        && bed < downstream
                        && downstream <= level
                    {
                        rivers.remove(&q);
                        frontier.push((q, level));
                    }
                }
            }
            assert!(
                rivers.is_empty(),
                "{} river columns require climbing in basin {owner:?}, seed {seed}, e.g. {:?}",
                rivers.len(),
                rivers.iter().min_by_key(|(p, _)| *p)
            );
        }
    }
}
