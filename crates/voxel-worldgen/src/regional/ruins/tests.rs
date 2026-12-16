//! Real-world distribution and independent whole-site consistency checks.
use super::*;
use crate::regional::erosion::REGION;
use std::{collections::BTreeMap, path::Path};
use voxel_assets::ContentRules;

/// Load the shipped plans, materials and regional settings together.
fn pack() -> (ContentRules, WorldgenConfig) {
    let rules = ContentRules::load_dir(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/content"),
    )
    .unwrap();
    let config = serde_json::from_str(&rules.worldgen.0).unwrap();
    (rules, config)
}

impl Survey<'_> {
    /// Attribute each rejection to its first failing stage and print accepted sites for replay.
    fn outcome(&self, cell: I64Vec2) -> &'static str {
        let anchor = self.anchor(cell);
        if !self.wins(cell, anchor) {
            return "spacing";
        }
        let Some(site) = self.choose(cell, anchor) else {
            let s = self.region.surface(self.config, anchor);
            return if s.terrain.water.is_some() {
                "water"
            } else if matches!(s.biome, Biome::Forest | Biome::MixedForest)
                || FACINGS.iter().any(|&f| self.bank(anchor, f).is_some())
            {
                "foundation"
            } else {
                "habitat"
            };
        };
        if !self.clear(&site) {
            return "clearance";
        }
        let plot = site.plot;
        let kind = if plot.layout.radius == RUIN_RADIUS {
            "cottage"
        } else {
            "bridgehead"
        };
        let mut writes = Vec::new();
        site.emit(
            plot.center - I64Vec2::splat(16),
            self.plans.cobble,
            &mut writes,
        );
        let fill = writes.iter().filter(|w| w.y < site.base).count();
        println!(
            "SITE {} {kind} {} {} {} {} {} {fill} {:?} {} {}",
            self.config.seed,
            plot.center.x,
            site.base,
            plot.center.y,
            plot.front.x,
            plot.front.y,
            self.region.surface(self.config, plot.center).biome,
            cell.x,
            cell.y
        );
        kind
    }
}

/// Survey only coarse candidates. The window is in raw-anchor space so shifted
/// bridgeheads do not duplicate a candidate on the boundary of a region.
#[test]
#[ignore = "full 4096x4096 distribution across eight signed seeds"]
fn distribution() {
    let (rules, mut config) = pack();
    // Pin counts separately from the spawn survey, which happens to contain no ruins.
    for (seed, cottages, bridges) in [
        (i32::MIN, 62, 63),
        (-1_980_697_397, 119, 42),
        (-1, 80, 41),
        (0, 84, 64),
        (1, 43, 46),
        (20_261_128, 49, 57),
        (123_456_789, 78, 42),
        (i32::MAX, 63, 37),
    ] {
        config.seed = seed;
        let ids =
            Palette::try_from((&config, rules.blocks.0.as_ref())).unwrap();
        let mut counts = BTreeMap::<&str, usize>::new();
        let stride = i64::from(REGION) / GRID;
        for region_z in -4..4 {
            for region_x in -4..4 {
                let region = Region::build(&config, (region_x, region_z));
                let survey = Survey::new(&config, &region, &ids).unwrap();
                for z in 0..stride {
                    for x in 0..stride {
                        let cell = I64Vec2::new(
                            i64::from(region_x) * stride + x,
                            i64::from(region_z) * stride + z,
                        );
                        *counts.entry(survey.outcome(cell)).or_default() += 1;
                    }
                }
            }
        }
        println!("TOTAL {seed} {counts:?}");
        assert_eq!(counts.values().sum::<usize>(), 4096);
        assert_eq!(counts["cottage"], cottages, "seed={seed}");
        assert_eq!(counts["bridgehead"], bridges, "seed={seed}");
    }
}

/// A missing role, forbidden symbol or unsupported course must fail pack compilation.
#[test]
fn materials_and_plans_are_checked_before_generation() {
    use voxel_block::RegistryBuilder;
    let (rules, mut config) = pack();
    let blocks = rules.blocks.0.as_ref();
    let plans = config.ruins.take().unwrap();
    let minimal = Palette::try_from((&config, blocks)).unwrap();
    assert!(minimal.ruins.is_none());
    let empty = RegistryBuilder::builder()
        .states(&Default::default())
        .data(&Default::default())
        .models(&Default::default())
        .textures(&Default::default())
        .tags(&Default::default())
        .build()
        .build()
        .unwrap();
    let missing = Ruins::try_from((&plans, &empty)).err().unwrap();
    assert!(missing.to_string().contains("material C"));
    for (row, reason) in [
        ("!CCS.CC", "unknown symbol"),
        ("CCCS.C", "7 by 7"),
        (".CCS.CC", "unsupported cell"),
        ("SCCS.CC", "unsupported cell"),
        ("Chest..", "unknown symbol"),
    ] {
        let mut bad = plans.clone();
        bad.cottage[0][0] = row.to_owned();
        let error = Ruins::try_from((&bad, blocks)).err().unwrap();
        assert!(error.to_string().contains(reason), "{error}");
    }
    let mut bad = plans.clone();
    bad.bridgehead.pop();
    assert!(Ruins::try_from((&bad, blocks)).is_err());
    let mut bad = plans;
    bad.bridgehead[1].pop();
    assert!(Ruins::try_from((&bad, blocks)).is_err());
}

/// Count every possible footing, even on a flat seed where none would be emitted.
#[test]
fn plan_budget_includes_the_possible_foundation() {
    let (rules, config) = pack();
    let mut plans = config.ruins.unwrap();
    let blocks = rules.blocks.0.as_ref();
    plans.bridgehead = vec![vec![".....".to_owned(); 5]; HEIGHT];
    let empty = Ruins::try_from((&plans, blocks)).err().unwrap();
    assert!(empty.to_string().contains("1..=77"));

    // Two full courses and 25 potential footings leave room for two top cells.
    plans.bridgehead[..2].fill(vec!["CCCCC".to_owned(); 5]);
    plans.bridgehead[2][0] = "CC...".to_owned();
    Ruins::try_from((&plans, blocks))
        .expect("77 writes including all footings");
    plans.bridgehead[2][0] = "CCC..".to_owned();
    let overflow = Ruins::try_from((&plans, blocks)).err().unwrap();
    assert!(overflow.to_string().contains("1..=77"));
}

impl Plot<'_> {
    /// Reassemble independently emitted fragments on a slope that drops along local -X.
    fn reassembled(
        self,
        cobble: BlockId,
    ) -> BTreeMap<([i64; 2], i32), BlockId> {
        let center = self.center;
        let mut site = Site {
            plot: self,
            base: 31,
            ground: [30; AREA],
        };
        for (height, stack) in site.ground.iter_mut().zip(&self.layout.stacks) {
            *height -= i32::from(stack.offset.x < 0);
        }
        let mut actual = BTreeMap::new();
        let size = I64Vec2::splat(32);
        let first =
            (center - I64Vec2::splat(self.layout.radius)).div_euclid(size);
        let last =
            (center + I64Vec2::splat(self.layout.radius)).div_euclid(size);
        for a in (first.x..=last.x).rev() {
            for b in (first.y..=last.y).rev() {
                let origin = I64Vec2::new(a, b) * 32;
                let mut writes = Vec::new();
                site.emit(origin, cobble, &mut writes);
                for w in writes {
                    assert!(w.column < 1024);
                    let delta = origin - center
                        + I64Vec2::new(
                            (w.column % 32) as i64,
                            (w.column / 32) as i64,
                        );
                    assert!(
                        actual
                            .insert((delta.to_array(), w.y), w.state)
                            .is_none()
                    );
                }
            }
        }
        actual
    }
}

/// Rotate each plan in signed coordinates and reassemble its fragments across the XZ cuts.
#[test]
fn rotations_preserve_gaps_axes_counts_and_one_block_footings() {
    let (rules, config) = pack();
    let blocks = rules.blocks.0.as_ref();
    let plans =
        Ruins::try_from((config.ruins.as_ref().unwrap(), blocks)).unwrap();
    let anchors = [-513, -512, -33, -32, -1, 0, 31, 32, 511, 512];
    for (layout, counts, totals) in [
        (&plans.cottage, [29, 12, 7], [21, 12, 8, 7, 0]),
        (&plans.bridgehead, [21, 7, 3], [9, 5, 10, 5, 2]),
    ] {
        for front in FACINGS {
            let beam = if front.x == 0 {
                "oak_log[axis=z]"
            } else {
                "oak_log[axis=x]"
            };
            let roles = [
                "cobblestone",
                "stone_slab[half=bottom]",
                "oak_planks",
                "oak_log[axis=y]",
                beam,
            ]
            .map(|name| blocks.state_by_name(name).unwrap());
            let mut materials = [0; 5];
            let mut layers = [0; 3];
            let mut expected = BTreeMap::new();
            for stack in &layout.stacks {
                let [u, v] = stack.offset.to_array();
                let delta =
                    [v * front.x + u * front.y, v * front.y - u * front.x];
                for (y, states) in stack.layers.iter().enumerate() {
                    let id = states[usize::from(front.x != 0)];
                    if id == BlockId::AIR {
                        continue;
                    }
                    let role = roles
                        .iter()
                        .position(|&material| material == id)
                        .unwrap();
                    materials[role] += 1;
                    layers[y] += 1;
                    expected.insert((delta, 31 + y as i32), id);
                    // A half-plot slope exercises both filled and unfilled columns.
                    if y == 0 && u < 0 {
                        expected.insert((delta, 30), plans.cobble);
                    }
                }
            }
            assert_eq!(materials, totals);
            assert_eq!(layers, counts);
            let gap = if layout.radius == 3 {
                [3 * front.x, 3 * front.y]
            } else {
                [2 * front.x + front.y, 2 * front.y - front.x]
            };
            assert!(!expected.contains_key(&(gap, 31)));
            for x in anchors {
                for z in anchors {
                    let center = I64Vec2::new(x, z);
                    let plot = Plot {
                        center,
                        front,
                        layout,
                    };
                    let actual = plot.reassembled(plans.cobble);
                    assert_eq!(actual, expected, "at {center} facing {front}");
                }
            }
        }
    }
}

/// A bridge requires at least two wet front cells, another row, and low fall.
#[test]
fn water_metadata_alone_does_not_make_a_landing() {
    let river = |level| TerrainSurface {
        ground: 99,
        water: Some((WaterBody::River, level)),
    };
    let dry = TerrainSurface {
        ground: 99,
        water: None,
    };
    let wet = river(100);
    assert_eq!(wet.landing_level(river(101), [dry, wet]), Some(100));
    assert_eq!(wet.landing_level(river(102), [wet, wet]), None);
    assert_eq!(wet.landing_level(dry, [wet, wet]), None);
    assert_eq!(wet.landing_level(wet, [dry, dry]), None);
    for invalid in [
        dry,
        river(99),
        river(98),
        TerrainSurface {
            ground: 90,
            water: Some((WaterBody::Lake, 100)),
        },
        TerrainSurface {
            ground: 90,
            water: Some((WaterBody::Ocean, 100)),
        },
    ] {
        assert_eq!(invalid.landing_level(wet, [wet, wet]), None);
        assert_eq!(wet.landing_level(invalid, [wet, wet]), None);
        assert_eq!(wet.landing_level(wet, [invalid, dry]), None);
    }
}

/// Reject a cavity reaching either support cell, even when its floor holds an ore.
#[test]
fn foundations_require_two_intact_subsurface_cells() {
    let (rules, mut config) = pack();
    config.seed = 147486;
    let ids = Palette::try_from((&config, rules.blocks.0.as_ref())).unwrap();
    let region = Region::build(&config, (0, 0));
    let survey = Survey::new(&config, &region, &ids).unwrap();
    let surface = region.surface(&config, I64Vec2::splat(-2));
    let cave = |roof| {
        Some(Cave {
            floor: surface.terrain.ground - 10,
            roof: surface.terrain.ground - roof,
            feature: ids.rock,
        })
    };
    assert!(survey.supported(surface, [None, None, cave(2)]));
    assert!(!survey.supported(surface, [None, cave(1), None]));
    assert!(!survey.supported(surface, [cave(0), None, None]));
    // Use a real local hillside and require every column in the plot to participate.
    let plot = Plot {
        center: I64Vec2::splat(-2),
        front: I64Vec2::Y,
        layout: &survey.plans.cottage,
    };
    assert!(survey.foundation(plot, None).is_some());
    let steep = (0..250)
        .map(|x| Plot {
            center: I64Vec2::new(x, 4),
            ..plot
        })
        .find(|p| {
            let heights =
                p.layout.stacks.iter().map(|s| {
                    region.sample(&config, p.point(s.offset)).0.ground
                });
            heights.clone().max().unwrap() - heights.min().unwrap() > 1
        })
        .expect("steep forest edge");
    assert!(survey.foundation(steep, None).is_none());
}

/// Compare a shifted, uncut natural site to eight independently requested
/// slices. Both fixtures straddle four regions; the cottage also straddles Y.
#[test]
fn natural_sites_reassemble_across_region_corners_and_vertical_cuts() {
    use crate::{TerrainGenerator, regional::column::Tile};
    use glam::{IVec3, Vec3Swizzles};
    use voxel_chunk::LocalPos;
    let (rules, mut config) = pack();
    let blocks = rules.blocks.0.as_ref();
    for (seed, corner, expected) in [
        (147_486, IVec3::new(0, 192, 0), 48 + 20),
        (20_261_128, IVec3::new(-52_736, 160, 148_480), 31),
    ] {
        config.seed = seed;
        let ids = Palette::try_from((&config, blocks)).unwrap();
        let region = Region::build(&config, Region::key(corner.x, corner.z));
        let origin = corner - IVec3::splat(16);
        let whole =
            Tile::build(&config, &region, &ids, origin.xz().as_i64vec2())
                .slice(origin.y, &ids, config.dirt_depth);
        let fresh = || TerrainGenerator::new(config.clone(), blocks).unwrap();
        let sequential = fresh();
        let parallel = fresh();
        let mut bare = config.clone();
        bare.ruins = None;
        let natural = TerrainGenerator::new(bare, blocks).unwrap();
        let positions: [ChunkPos; 8] = std::array::from_fn(|i| {
            let offset = IVec3::new(
                i as i32 & 1,
                (i as i32 >> 1) & 1,
                (i as i32 >> 2) & 1,
            );
            ChunkPos::from_world(origin + offset * 16).0
        });
        let mut slices = BTreeMap::new();
        for pos in positions {
            slices.insert(pos, sequential.generate(pos));
        }
        std::thread::scope(|scope| {
            for pos in positions.into_iter().rev() {
                let original = &slices[&pos];
                let g = &parallel;
                scope.spawn(move || {
                    assert_eq!(g.generate(pos), *original, "{seed} {pos:?}")
                });
            }
        });
        assert_eq!(parallel.erosion_cache_stats().builds, 4);
        let mut changed = 0;
        for (pos, slice) in &slices {
            let baseline = natural.generate(*pos);
            assert_eq!(slice.visuals(), baseline.visuals());
            slice.for_each_matching(
                |_| true,
                |local, id| {
                    let delta = pos.origin() + local.as_ivec3() - origin;
                    if delta.min_element() >= 0
                        && delta.max_element() < Chunk::SIZE
                    {
                        let p = delta.as_uvec3();
                        assert_eq!(
                            id,
                            whole.get(LocalPos::new(p.x, p.y, p.z).unwrap()),
                            "{seed} {delta:?}"
                        );
                    }
                    let old = baseline.get(local);
                    if old != id {
                        assert!(
                            blocks.placement_target(old)
                                && blocks.state(old).fluid.is_none()
                        );
                        assert!(!blocks.is_chest(id) && !blocks.is_furnace(id));
                        changed += 1;
                    }
                },
            );
        }
        assert_eq!(changed, expected, "seed {seed}");
    }
}

/// Exercise both bounded caches without keeping an Arc to the original tile.
#[test]
#[ignore = "evict 1024 real tiles and 96 regional solves"]
fn regeneration_after_eviction_keeps_the_complete_site() {
    use crate::TerrainGenerator;
    use glam::IVec3;
    let (rules, mut config) = pack();
    config.seed = 147_486;
    let generator = TerrainGenerator::new(config, &rules.blocks.0).unwrap();
    let at = ChunkPos::from_world(IVec3::new(-2, 191, -2)).0;
    let first = generator.generate(at);
    assert!(generator.resident_tile((-1, -1)).is_some());
    for index in 0..1024 {
        let pos = ChunkPos(IVec3::new(16 * (index / 10), 6, index % 10));
        generator.biome_tile(pos).unwrap();
    }
    assert!(generator.resident_tile((-1, -1)).is_none());
    let before = generator.erosion_cache_stats();
    assert_eq!(before.entries, 96);
    assert_eq!(first, generator.generate(at));
    let after = generator.erosion_cache_stats();
    assert_eq!(after.builds, before.builds + 1);
    println!("eviction {after:?}");
}

/// Extreme coordinates still allow the widened probe halo, but cannot host a clipped site.
#[test]
fn signed_world_edges_and_competing_raw_anchors_are_bounded() {
    let (rules, config) = pack();
    let ids = Palette::try_from((&config, rules.blocks.0.as_ref())).unwrap();
    for x in [i32::MIN, i32::MAX] {
        for z in [i32::MIN, i32::MAX] {
            let region = Region::build(&config, Region::key(x, z));
            let survey = Survey::new(&config, &region, &ids).unwrap();
            let edge = I64Vec2::new(x.into(), z.into());
            assert!(
                survey
                    .choose(edge.div_euclid(I64Vec2::splat(GRID)), edge)
                    .is_none()
            );
            let size = I64Vec2::splat(32);
            let origin = edge.div_euclid(size) * size;
            let writes = survey.writes(origin);
            assert!(writes.len() <= 4 * 77);
            assert!(writes.iter().all(|write| write.column < 1024));
        }
    }
    let region = Region::build(&config, (0, 0));
    let survey = Survey::new(&config, &region, &ids).unwrap();
    let mut conflicts = 0;
    for x in -16..16 {
        for z in -16..16 {
            let cell = I64Vec2::new(x, z);
            let a = survey.anchor(cell);
            assert_eq!(a.div_euclid(I64Vec2::splat(GRID)), cell);
            if !survey.wins(cell, a) {
                continue;
            }
            for dx in -1..=1 {
                for dz in -1..=1 {
                    let other = cell + I64Vec2::new(dx, dz);
                    let b = survey.anchor(other);
                    if other != cell && (a - b).abs().max_element() < SEPARATION
                    {
                        conflicts += 1;
                        assert!(!survey.wins(other, b));
                    }
                }
            }
        }
    }
    assert!(conflicts > 50);
}
