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
    /// Group candidate failures and print the actual selected layout for replay.
    fn outcome(&self, cell: I64Vec2) -> &'static str {
        let anchor = self.anchor(cell);
        if !self.wins(cell, anchor) {
            return "spacing";
        }
        let Some(site) = self.choose(cell, anchor) else {
            // The selector also rejects density draws. Re-probing the biome cannot tell why.
            return "unselected";
        };
        if !self.clear(&site) {
            return "clearance";
        }
        let plot = site.plot;
        // Different plans deliberately share a radius, so identify the compiled role.
        let kind = plot.layout.kind.shape().0;
        let biome = self.region.surface(self.config, plot.center).biome;
        assert!(plot.layout.kind.fits(biome));
        if plot.layout.kind == RuinKind::Terrace {
            // The downhill stairs must follow an actual drop, even at a regional seam.
            let ground = |v| {
                self.region
                    .sample(self.config, plot.center + plot.front * v)
                    .0
                    .ground
            };
            assert!((2..=3).contains(&(ground(-4) - ground(4))));
            assert!((2..=3).contains(&(site.base - site.floor)));
        } else {
            assert!(site.base - site.floor <= 1);
        }
        let mut writes = Vec::new();
        // Low writes now include wall courses and fallen blocks as well as footings.
        self.emit(&site, plot.center - I64Vec2::splat(16), &mut writes);
        // Check the entire window for lost accents on small or buried structures.
        for state in [self.plans.cobble, self.plans.mossy, self.plans.bricks] {
            assert!(
                writes.iter().any(|w| w.state == state),
                "at {}",
                plot.center
            );
        }
        assert!(writes.len() <= MAX_WRITES);
        let low = writes.iter().filter(|w| w.y < site.base).count();
        println!(
            "SITE {} {kind} {} {} {} {} {} {low} {:?} {} {}",
            self.config.seed,
            plot.center.x,
            site.base,
            plot.center.y,
            plot.front.x,
            plot.front.y,
            biome,
            cell.x,
            cell.y
        );
        kind
    }
}

/// The shipped meadow at this anchor fails the density draw before any foundation check.
#[test]
fn density_rejections_are_not_reported_as_failed_foundations() {
    let (rules, config) = pack();
    let ids = Palette::try_from((&config, rules.blocks.0.as_ref())).unwrap();
    let region = Region::build(&config, (-4, -4));
    let survey =
        Survey::new(&config, &region, &ids, I64Vec2::ZERO, &[]).unwrap();
    let cell = I64Vec2::splat(-32);
    assert_eq!(survey.anchor(cell), I64Vec2::new(-1998, -2038));
    assert_eq!(survey.outcome(cell), "unselected");
}

/// Survey only coarse candidates. The window is in raw-anchor space so shifted
/// bridgeheads do not duplicate a candidate on the boundary of a region.
#[test]
#[ignore = "full 4096x4096 distribution across eight signed seeds"]
fn distribution() {
    let (rules, mut config) = pack();
    // Survey without a tile cache to cross-check the shipping path that borrows local columns.
    // Use the documented table order, independent of map iteration and rejection counts.
    let names = [
        "cottage",
        "bridgehead",
        "watchtower",
        "longhouse",
        "enclosure",
        "well",
        "gateway",
        "standing_stones",
        "terrace",
        "chimney",
    ];
    for (seed, expected) in [
        (i32::MIN, [34, 63, 28, 51, 19, 27, 28, 30, 31, 40]),
        (-1_980_697_397, [64, 42, 19, 20, 16, 18, 9, 13, 32, 35]),
        (-1, [41, 41, 29, 14, 12, 13, 17, 15, 42, 30]),
        (0, [47, 64, 34, 24, 17, 16, 15, 14, 34, 30]),
        (1, [23, 46, 14, 14, 9, 24, 13, 18, 17, 21]),
        (20_261_128, [27, 57, 23, 28, 20, 27, 6, 13, 46, 29]),
        (123_456_789, [34, 42, 25, 26, 16, 14, 21, 21, 32, 29]),
        (i32::MAX, [29, 37, 18, 19, 9, 13, 9, 10, 28, 28]),
    ] {
        config.seed = seed;
        let ids =
            Palette::try_from((&config, rules.blocks.0.as_ref())).unwrap();
        let mut counts = BTreeMap::<&str, usize>::new();
        let stride = i64::from(REGION) / GRID;
        for region_z in -4..4 {
            for region_x in -4..4 {
                let region = Region::build(&config, (region_x, region_z));
                let survey =
                    Survey::new(&config, &region, &ids, I64Vec2::ZERO, &[])
                        .unwrap();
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
        assert_eq!(names.map(|name| counts[name]), expected, "seed={seed}");
    }
}

/// Duplicate names must survive the test fixture and fail before either layout can win.
#[test]
fn layout_keys_must_be_unique_regardless_of_order() {
    use RuinKind::*;
    let (rules, config) = pack();
    let plans = config.ruins.unwrap();
    let [cottage, bridge, stones] = [Cottage, Bridgehead, StandingStones]
        .map(|kind| serde_json::to_string(&plans[&kind]).unwrap());
    // Inject raw members into a complete pack. A JSON Value would discard duplicates.
    let parse =
        |members: &str| {
            let raw = include_str!("../../../tests/fixtures/flat.json")
                .replacen('{', &format!(r#"{{"ruins":{{{members}}},"#), 1);
            serde_json::from_str::<WorldgenConfig>(&raw)
        };
    let required = format!(r#""cottage":{cottage},"bridgehead":{bridge}"#);
    let optional = format!(r#""standing_stones":{stones}"#);
    for (name, members) in [
        ("cottage", format!(r#""cottage":[],{required}"#)),
        ("cottage", format!(r#"{required},"cottage":[]"#)),
        (
            "standing_stones",
            format!("{required},{optional},{optional}"),
        ),
    ] {
        let err = parse(&members).unwrap_err().to_string();
        assert!(err.contains("duplicate") && err.contains(name), "{err}");
    }
    let a = parse(&format!("{required},{optional}")).unwrap();
    let b = parse(&format!("{optional},{required}")).unwrap();
    assert_eq!(a, b);
    Ruins::try_from((a.ruins.as_ref().unwrap(), rules.blocks.0.as_ref()))
        .expect("reordered plans");
}

/// Two-plan content still produces its original woodland site and never grows a meadow cottage.
#[test]
fn optional_layouts_preserve_the_two_plan_pack() {
    use RuinKind::*;
    let (rules, mut config) = pack();
    let blocks = rules.blocks.0.as_ref();
    serde_json::from_str::<crate::RuinLayouts>(r#"{"unknown":[]}"#)
        .expect_err("unrecognized layouts must fail at the pack boundary");
    let plans = config.ruins.as_mut().unwrap();
    plans.retain(|&kind, _| matches!(kind, Cottage | Bridgehead));
    for required in [Cottage, Bridgehead] {
        let mut incomplete = plans.clone();
        incomplete.remove(&required);
        let error = Ruins::try_from((&incomplete, blocks)).err().unwrap();
        assert!(error.to_string().contains(required.shape().0));
    }
    let ids = Palette::try_from((&config, blocks)).unwrap();
    // These real plots draw a tower and a longhouse with all plans enabled.
    for (x, z, expected) in
        [(-100_350, -242_176, Some(Cottage)), (18, -107, None)]
    {
        let region = Region::build(&config, Region::key(x, z));
        let survey =
            Survey::new(&config, &region, &ids, I64Vec2::ZERO, &[]).unwrap();
        let point = I64Vec2::new(x.into(), z.into());
        let cell = point.div_euclid(I64Vec2::splat(GRID));
        assert_eq!(survey.anchor(cell), point);
        let site = survey.choose(cell, point).filter(|s| survey.clear(s));
        assert_eq!(site.map(|s| s.plot.layout.kind), expected);
    }
}

/// Exercise every habitat and pin a replayable natural site per layout in the regular suite.
#[test]
fn shipped_seed_selects_all_ten_sites_without_flattening_their_foundations() {
    use RuinKind::*;
    let (rules, config) = pack();
    let ids = Palette::try_from((&config, rules.blocks.0.as_ref())).unwrap();
    for (kind, x, z, expected, budget) in [
        (Cottage, 37, -902, 47, 53),
        (Bridgehead, -400, -492, 28, 36),
        (Watchtower, 1575, -1672, 101, 107),
        (Longhouse, 18, -107, 89, 96),
        (Enclosure, -136, -45, 60, 64),
        (Well, 161, -1115, 54, 55),
        (Gateway, -26, 1299, 46, 63),
        (StandingStones, -1706, 1585, 53, 55),
        (Terrace, -1207, -83, 65, 104),
        (Chimney, 1498, -1880, 44, 45),
    ] {
        let region = Region::build(&config, Region::key(x, z));
        let center = I64Vec2::new(x.into(), z.into());
        let origin = center - I64Vec2::splat(16);
        let survey = Survey::new(&config, &region, &ids, origin, &[]).unwrap();
        let cell = center.div_euclid(I64Vec2::splat(GRID));
        let anchor = survey.anchor(cell);
        let site = survey.choose(cell, anchor).expect("natural site");
        assert_eq!((site.plot.layout.kind, site.plot.center), (kind, center));
        assert!(survey.wins(cell, anchor) && survey.clear(&site));
        // Count the text independently, reserving a footing even for a flat bridge deck.
        let rows = &config.ruins.as_ref().unwrap()[&kind];
        let maximum: usize = rows
            .iter()
            .flatten()
            .flat_map(|row| row.bytes())
            .map(|symbol| match symbol {
                b'.' | b'A' => 0,
                b'D' => 2,
                _ => 1,
            })
            .sum();
        assert_eq!(maximum, budget, "{kind:?}");
        let writes = survey.writes();
        assert_eq!(writes.len(), expected, "{kind:?}");
        for w in writes {
            let p = origin
                + I64Vec2::new(
                    i64::from(w.column % 32),
                    i64::from(w.column / 32),
                );
            assert!(w.y > region.sample(&config, p).0.ground);
        }
    }
}

/// An interrupted header, missing pier, rotated beam or detached vine invalidates the whole plan.
#[test]
fn wide_openings_require_unbroken_headers_and_grounded_piers() {
    use RuinKind::*;
    let (rules, config) = pack();
    let plans = config.ruins.unwrap();
    let blocks = rules.blocks.0.as_ref();
    Ruins::try_from((&plans, blocks)).expect("both shipped arch shoulders");
    // Keep both piers and the upper header intact, but hang a lone stone in mid-span.
    let mut gate = vec![vec![".........".to_owned(); 9]; 6];
    for layer in &mut gate[..3] {
        layer[4] = "..WAAAW..".into();
    }
    gate[3][4] = "..WAWAW..".into();
    gate[4][4] = "..WWWWW..".into();
    let mut changed = plans.clone();
    changed.insert(Gateway, gate);
    let error = Ruins::try_from((&changed, blocks))
        .err()
        .expect("a shoulder must touch a pier");
    assert!(error.to_string().contains("(4,3,4)"), "{error}");
    // A continuous lower lintel may span the center even with another course on top.
    changed.get_mut(&Gateway).unwrap()[3][4] = "..WWWWW..".into();
    Ruins::try_from((&changed, blocks)).expect("continuous lower lintel");
    // A broken pier can invalidate a neighboring header before its own stack fails.
    for (kind, y, z, row, fault) in [
        (Gateway, 4, 4, "..RWWWW..", "(3,3,4): header"),
        (Gateway, 4, 4, "..WW.WW..", "(3,3,4): header"),
        (Gateway, 0, 4, "WWWVAAWWR", "(3,0,4): vine must"),
        (Gateway, 0, 4, "WWWAAVWWR", "(5,0,4): vine chain"),
        (Well, 4, 1, "...R...", "(3,4,2): header"),
        // A full-height opening must point to its last real layer, never padding.
        (Well, 4, 2, "...A...", "(3,4,2): header"),
        (Well, 4, 3, "...W...", "(3,4,2): header"),
        (Well, 1, 3, "...V...", "(3,1,3): vine chain"),
        (Well, 3, 3, "...A...", "(3,2,3): vine must"),
    ] {
        let mut bad = plans.clone();
        bad.get_mut(&kind).unwrap()[y][z] = row.to_owned();
        let error = Ruins::try_from((&bad, blocks)).err().unwrap();
        assert!(error.to_string().contains(fault), "{error}");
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
    // Slabs are no longer construction materials. A vine bay needs a complete
    // lintel and solid piers on the correct axis, independent of optional debris.
    for (y, z, row, reason) in [
        (0, 0, "S......", "unknown symbol S at (0,0,0)"),
        (0, 0, "......", "7 by 7"),
        (0, 0, "Chest..", "unknown symbol"),
        (0, 1, "..VWW.G", "(1,1,1): missing support"),
        (0, 1, ".RVWW.G", "(1,1,1): missing support"),
        (1, 1, ".W.WW..", "(2,0,1): opening"),
        (2, 1, ".W.W...", "(2,2,1): header"),
        (2, 1, ".WZW...", "(2,2,1): header"),
        (2, 1, ".RWW...", "(2,2,1): header"),
        (2, 1, ".LWW...", "(1,2,1): stump"),
        (2, 1, ".WVW...", "(2,0,1): vine chain"),
        (2, 1, ".WAW...", "(2,0,1): vine must"),
    ] {
        let mut bad = plans.clone();
        bad.get_mut(&RuinKind::Cottage).unwrap()[y][z] = row.to_owned();
        let error = Ruins::try_from((&bad, blocks)).err().unwrap();
        assert!(error.to_string().contains(reason), "{error}");
    }
    let mut bad = plans.clone();
    bad.get_mut(&RuinKind::Bridgehead).unwrap().pop();
    assert!(Ruins::try_from((&bad, blocks)).is_err());
    let mut bad = plans;
    bad.get_mut(&RuinKind::Bridgehead).unwrap()[1].pop();
    assert!(Ruins::try_from((&bad, blocks)).is_err());
}

/// Reject oversized plans before generation and keep footings restricted to the dry river deck.
#[test]
fn plan_budget_and_deck_footings_are_bounded() {
    let (rules, config) = pack();
    let mut plans = config.ruins.unwrap();
    let blocks = rules.blocks.0.as_ref();
    let mut rows = vec![vec!["...........".to_owned(); 11]; 6];
    plans.insert(RuinKind::Longhouse, rows.clone());
    let empty = Ruins::try_from((&plans, blocks)).err().unwrap();
    assert!(empty.to_string().contains("1..=128"));
    // A full first course leaves seven places under the larger per-site limit.
    rows[0].fill("WWWWWWWWWWW".to_owned());
    rows[1][0] = "WWWWWWW....".to_owned();
    plans.insert(RuinKind::Longhouse, rows.clone());
    Ruins::try_from((&plans, blocks)).expect("exactly 128 writes");
    rows[1][0] = "WWWWWWWR...".to_owned();
    plans.insert(RuinKind::Longhouse, rows.clone());
    let overflow = Ruins::try_from((&plans, blocks)).err().unwrap();
    assert!(overflow.to_string().contains("1..=128"));
    rows[1][0] = "...........".to_owned();
    rows[0][0] = "DDDDDDDDDDD".to_owned();
    plans.insert(RuinKind::Longhouse, rows);
    assert!(Ruins::try_from((&plans, blocks)).is_err());
}

impl Survey<'_> {
    /// Reassemble independently emitted fragments in reverse tile order.
    fn reassembled(
        &self,
        site: &Site<'_>,
    ) -> BTreeMap<([i64; 2], i32), BlockId> {
        let center = site.plot.center;
        let mut actual = BTreeMap::new();
        let size = I64Vec2::splat(32);
        let extent = I64Vec2::splat(site.plot.layout.radius);
        let first = (center - extent).div_euclid(size);
        let last = (center + extent).div_euclid(size);
        for a in (first.x..=last.x).rev() {
            for b in (first.y..=last.y).rev() {
                let origin = I64Vec2::new(a, b) * 32;
                let mut writes = Vec::new();
                self.emit(site, origin, &mut writes);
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

    /// Check the text plan independently of the compiled stack order and orientation.
    fn check_slope(&self, plot: Plot<'_>, rows: &[Vec<String>]) {
        let layout = plot.layout;
        // Fix the slope in world space so rotation puts the vine opening on
        // both the buried and the exposed side of the same hill.
        let height = |delta: I64Vec2| 30 - i32::from(delta.x + delta.y < 0);
        let mut ground = [30; AREA];
        for (h, stack) in ground.iter_mut().zip(&layout.stacks) {
            *h = height(plot.point(stack.offset) - plot.center);
        }
        let site = Site::builder()
            .plot(plot)
            .base(31)
            .floor(30)
            .ground(ground)
            // This synthetic grade isolates construction after clearance has passed.
            .scatter_blocked(false)
            .build();
        let mut cells = self.reassembled(&site);
        let plans = self.plans;
        let beam = plans.beam[usize::from(plot.front.x != 0)];
        for required in [plans.cobble, plans.bricks, plans.mossy] {
            assert!(cells.values().any(|&id| id == required));
        }
        // The lower flank starts at 30. Earth hides its first course on the
        // upper flank. Only deck boards bridge the elevation.
        for (v, row) in rows[0].iter().enumerate() {
            for (u, bottom) in row.bytes().enumerate() {
                let dx = u as i64 - layout.radius;
                let dz = v as i64 - layout.radius;
                let delta = dx * plot.right + dz * plot.front;
                let ground = height(delta);
                let delta = delta.to_array();
                let base = match bottom {
                    b'W' | b'V' | b'A' => 30,
                    b'D' => 31,
                    _ => ground + 1,
                };
                if bottom == b'D' && ground == 29 {
                    assert_eq!(cells.remove(&(delta, 30)), Some(plans.cobble));
                }
                for (layer, lines) in rows.iter().enumerate() {
                    let y = base + layer as i32;
                    let id = cells.remove(&(delta, y));
                    let symbol = lines[v].as_bytes()[u];
                    if y <= ground || matches!(symbol, b'.' | b'A') {
                        assert_eq!(id, None);
                        continue;
                    }
                    if matches!(symbol, b'G' | b'R') && id.is_none() {
                        continue;
                    }
                    let id = id.unwrap();
                    match symbol {
                        b'W' => {
                            assert!([plans.mossy, plans.bricks].contains(&id))
                        },
                        b'R' | b'C' => assert_eq!(id, plans.cobble),
                        b'L' => assert_eq!(id, plans.stump),
                        b'P' | b'D' => assert_eq!(id, plans.planks),
                        b'Z' => assert_eq!(id, beam),
                        b'G' => assert!(plans.plants.contains(&id)),
                        b'V' => assert_eq!(
                            id,
                            // Count exposed links independently of the compiled stack order.
                            if rows
                                .iter()
                                .enumerate()
                                .filter(|(n, layer)| {
                                    base + *n as i32 > ground
                                        && layer[v].as_bytes()[u] == b'V'
                                })
                                .count()
                                == 2
                            {
                                self.ids.liana
                            } else {
                                self.ids.ensnaring_vines
                            }
                        ),
                        _ => panic!("invalid symbol {symbol}"),
                    }
                }
            }
        }
        assert!(cells.is_empty(), "unexpected writes at {}", plot.center);
    }
}

/// Rotate and reflect each plan across signed tile and region boundaries.
#[test]
fn rotations_preserve_breaches_burial_beams_and_grounded_debris() {
    let (rules, config) = pack();
    let ids = Palette::try_from((&config, rules.blocks.0.as_ref())).unwrap();
    let plans = ids.ruins.as_ref().unwrap();
    let rows = config.ruins.as_ref().unwrap();
    let mut variants = std::collections::BTreeSet::new();
    // Keep the real soil probes in the region's sampling halo.
    for (key, anchors) in [
        ((-1, -1), [-513, -512, -33, -32, -1, 0]),
        ((0, 0), [-1, 0, 31, 32, 511, 512]),
    ] {
        let region = Region::build(&config, key);
        let survey =
            Survey::new(&config, &region, &ids, I64Vec2::ZERO, &[]).unwrap();
        // Compare every shipped silhouette with the original ASCII at both sides of a seam.
        assert_eq!(plans.layouts.len(), 10);
        for (kind, layout) in &plans.layouts {
            let rows = &rows[kind];
            for front in FACINGS {
                for x in anchors {
                    for z in anchors {
                        let plot =
                            survey.plot(I64Vec2::new(x, z), front, layout);
                        assert_eq!(plot.right.dot(front), 0);
                        variants
                            .insert((front.to_array(), plot.right.to_array()));
                        survey.check_slope(plot, rows);
                    }
                }
            }
        }
    }
    assert_eq!(variants.len(), 8, "both flanks in all four rotations");
}

/// A flora-free pack keeps the same masonry and gaps without writing air over the soil.
#[test]
fn optional_plants_can_be_omitted_without_changing_the_structure() {
    let (rules, mut config) = pack();
    config.seed = 147_486;
    let blocks = rules.blocks.0.as_ref();
    let region = Region::build(&config, (0, 0));
    let writes = |config: &WorldgenConfig| {
        let ids = Palette::try_from((config, blocks)).unwrap();
        Survey::new(config, &region, &ids, I64Vec2::splat(-16), &[])
            .unwrap()
            .writes()
    };
    let decorated = writes(&config);
    let structural: Vec<_> = decorated
        .iter()
        .copied()
        .filter(|w| blocks.state(w.state).solid)
        .collect();
    assert!(!structural.is_empty() && structural.len() < decorated.len());
    // No ecological sprite, including a registered ground plant, should be forced on this pack.
    config.blocks.flora = None;
    assert_eq!(writes(&config).as_ref(), structural);
}

/// A blocked bridge must keep its chosen bank until the whole site is vetoed on both tiles.
#[test]
fn bridge_clearance_reuses_scatter_without_rerolling_the_landing() {
    use crate::regional::column::Tile;
    let (rules, config) = pack();
    let blocks = rules.blocks.0.as_ref();
    let cell = I64Vec2::new(-825, 2320);
    let center = I64Vec2::new(-52_735, 148_481);
    // Both sides of the seam use the same natural terrain as the control.
    let mut bare = Palette::try_from((&config, blocks)).unwrap();
    bare.ruins = None;
    // Medium grass is confined to an optional plant. A reed lies under rubble
    // at (-52733, 148480), outside the tile containing this bridge's raw anchor.
    for (sprite, clear) in [("MediumGrass", true), ("Reed", false)] {
        let state = blocks
            .state_by_name(&format!("veloren_flora[source_sprite={sprite}]"))
            .unwrap();
        let mut ids = Palette::try_from((&config, blocks)).unwrap();
        ids.ruins.as_mut().unwrap().clearance[usize::from(state.0)] =
            Clearance::Blocked;
        for x in [-52_768, -52_736] {
            let origin = I64Vec2::new(x, 148_480);
            let region = Region::build(&config, Region::key(x as i32, 148_480));
            let survey =
                Survey::new(&config, &region, &ids, origin, &[]).unwrap();
            let site = survey
                .choose(cell, survey.anchor(cell))
                .expect("selected bank");
            assert_eq!(site.plot.layout.kind, RuinKind::Bridgehead);
            assert_eq!(
                (site.plot.center, site.plot.front),
                (center, I64Vec2::X)
            );
            assert_eq!(survey.clear(&site), clear);
            // The production tile has cached scatter on just one side of this seam.
            let slice = |ids: &Palette| {
                Tile::build(&config, &region, ids, origin).slice(
                    160,
                    ids,
                    config.dirt_depth,
                )
            };
            let built = slice(&ids);
            assert_eq!(built != slice(&bare), clear, "{sprite} at {origin}");
        }
    }
}

/// Pin every course of natural seven-block piers on both sides of the shade boundary.
#[test]
fn wall_weathering_preserves_seeded_courses_and_fixed_caps() {
    use crate::TerrainGenerator;
    use glam::IVec3;
    let (rules, config) = pack();
    let blocks = rules.blocks.0.as_ref();
    let generator = TerrainGenerator::new(config, blocks).unwrap();
    let moss = blocks.state_by_name("mossy_cobblestone").unwrap();
    let brick = blocks.state_by_name("weathered_stone_bricks").unwrap();
    // These chimney and tower columns include both fixed ends and all five random courses.
    for (foot, expected) in [
        (
            IVec3::new(1498, 152, -1882),
            [moss, brick, moss, brick, brick, moss, brick],
        ),
        (
            IVec3::new(1578, 153, -1673),
            [moss, brick, brick, moss, moss, brick, brick],
        ),
        (
            IVec3::new(1578, 153, -1671),
            [moss, brick, moss, brick, brick, brick, brick],
        ),
    ] {
        let slice = generator.generate(ChunkPos::from_world(foot).0);
        let actual = std::array::from_fn(|y| {
            slice.get(ChunkPos::from_world(foot + IVec3::Y * y as i32).1)
        });
        assert_eq!(actual, expected, "{foot}");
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

/// Real merged passages may meet the bottom support cell but must never carve it.
#[test]
fn shallowest_cave_roofs_leave_all_three_foundation_cells_intact() {
    use crate::regional::column::Tile;
    use glam::IVec3;
    let (rules, _) = pack();
    let mut config: WorldgenConfig =
        serde_json::from_str(include_str!("../../../tests/fixtures/flat.json"))
            .unwrap();
    // Lower a dry plain into the upper tunnel network so the depth clamp is exercised.
    config.sea_level = None;
    config.height_spline = vec![[0., -50.]];
    config.cave_min_depth = 0;
    config.cave_threshold = 1.;
    let ids = Palette::try_from((&config, rules.blocks.0.as_ref())).unwrap();
    let region = Region::build(&config, (0, 0));
    let tile = Tile::build(&config, &region, &ids, I64Vec2::ZERO);
    let bottom = -2 * Chunk::SIZE;
    let chunk = tile.slice(bottom, &ids, config.dirt_depth);
    let mut reached_limit = false;
    for z in 0..Chunk::SIZE {
        for x in 0..Chunk::SIZE {
            let surface = tile.at(x, z);
            let ground = surface.terrain.ground;
            let p = I64Vec2::new(x.into(), z.into());
            for cave in surface.caves(&config, p, &ids).into_iter().flatten() {
                assert!(cave.roof <= ground - 2, "{p}");
                reached_limit |= cave.roof == ground - 2;
            }
            for y in ground - 2..=ground {
                // Use the real signed chunk split to check the slice below Y=0.
                let (pos, local) = ChunkPos::from_world(IVec3::new(x, y, z));
                assert_eq!(pos.origin().y, bottom);
                assert_eq!(
                    chunk.get(local),
                    surface.substrate(y, &ids, config.dirt_depth)
                );
            }
        }
    }
    assert!(reached_limit, "the roof clamp must have a boundary case");
}

/// Soil, rock and the surface must all be solid under a site, including its empty cells.
#[test]
fn foundations_require_two_intact_subsurface_cells() {
    let (rules, mut config) = pack();
    config.seed = 147486;
    // The forest's extra soil layer puts grass, earth and then rock under this cottage.
    config.dirt_depth = 0;
    let mut ids =
        Palette::try_from((&config, rules.blocks.0.as_ref())).unwrap();
    let region = Region::build(&config, (0, 0));
    let center = I64Vec2::splat(-2);
    let surface = region.surface(&config, center);
    assert_eq!(
        [0, 1, 2].map(|dy| surface.substrate(
            surface.terrain.ground - dy,
            &ids,
            config.dirt_depth
        )),
        [ids.grass, ids.earth, ids.rock]
    );
    for material in [ids.grass, ids.earth, ids.rock] {
        // A custom non-solid replacement at any one of the three depths vetoes the site.
        let index = usize::from(material.0);
        ids.ruins.as_mut().unwrap().clearance[index] = Clearance::Blocked;
        let survey =
            Survey::new(&config, &region, &ids, I64Vec2::ZERO, &[]).unwrap();
        // Check this exact column so a different substrate elsewhere cannot mask a skipped depth.
        assert!(!survey.supported(surface));
        ids.ruins.as_mut().unwrap().clearance[index] = Clearance::Support;
    }
    let survey =
        Survey::new(&config, &region, &ids, I64Vec2::ZERO, &[]).unwrap();
    // Use a real local hillside and require every column in the plot to participate.
    // Rotate the real layout, including the seed-selected collapsed flank.
    let plot = survey.plot(
        center,
        I64Vec2::Y,
        &survey.plans.layouts[&RuinKind::Cottage],
    );
    assert!(survey.foundation(plot, None).is_some());
    let steep = (0..250)
        .map(|x| survey.plot(I64Vec2::new(x, 4), plot.front, plot.layout))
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

/// Compare a shifted, uncut natural site to eight independently requested slices.
/// All sites cross four regions, including the widest, tallest and steepest layouts.
#[test]
fn natural_sites_reassemble_across_region_corners_and_vertical_cuts() {
    use crate::{TerrainGenerator, regional::column::Tile};
    use RuinKind::*;
    use glam::{IVec3, Vec3Swizzles};
    use voxel_chunk::LocalPos;
    let (rules, mut config) = pack();
    let blocks = rules.blocks.0.as_ref();
    // Count only actual differences, including the optional plants on bare ground.
    for (seed, corner, center, kind, expected) in [
        (
            147_486,
            IVec3::new(0, 192, 0),
            IVec3::new(-2, 191, -2),
            Cottage,
            45,
        ),
        (
            20_261_128,
            IVec3::new(-52_736, 160, 148_480),
            IVec3::new(-52_735, 163, 148_481),
            Bridgehead,
            26,
        ),
        (
            20_261_128,
            IVec3::new(114_176, 160, -250_880),
            IVec3::new(114_176, 160, -250_881),
            Longhouse,
            73,
        ),
        (
            20_261_128,
            IVec3::new(-100_352, 160, -242_176),
            IVec3::new(-100_350, 155, -242_176),
            Watchtower,
            84,
        ),
        (
            20_261_128,
            IVec3::new(-17_408, 160, -86_528),
            IVec3::new(-17_408, 161, -86_526),
            Terrace,
            63,
        ),
    ] {
        let (_, radius, height) = kind.shape();
        let burial = if kind == Terrace { 3 } else { 1 };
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
        let mut layers = [false; 2];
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
                        // Confirm every change stays inside the original dry footprint,
                        // and check the actual holder even across a vertical boundary.
                        let at = pos.origin() + local.as_ivec3();
                        let offset = at - center;
                        assert!(
                            i64::from(offset.xz().abs().max_element())
                                <= radius
                        );
                        assert!((-burial..height as i32).contains(&offset.y));
                        layers[usize::from(at.y >= corner.y)] = true;
                        assert!(at.y > natural.surface_height(at.x, at.z));
                        assert!(
                            !blocks.is_chest(id)
                                && !blocks.is_furnace(id)
                                && !blocks.is_crafting_table(id)
                        );
                        assert!(blocks.is_supported(id, |side| {
                            let (pos, local) =
                                ChunkPos::from_world(at + side.normal());
                            Some(slices[&pos].get(local))
                        }));
                        changed += 1;
                    }
                },
            );
        }
        assert_eq!(changed, expected, "{kind:?} seed {seed}");
        if kind != Bridgehead {
            assert_eq!(layers, [true; 2], "{kind:?} crosses the vertical seam");
        }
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
            let edge = I64Vec2::new(x.into(), z.into());
            let size = I64Vec2::splat(32);
            let origin = edge.div_euclid(size) * size;
            // Exercise a complete off-tile survey even at both signed coordinate extremes.
            let survey =
                Survey::new(&config, &region, &ids, origin, &[]).unwrap();
            assert!(
                survey
                    .choose(edge.div_euclid(I64Vec2::splat(GRID)), edge)
                    .is_none()
            );
            let writes = survey.writes();
            assert!(writes.len() <= 4 * MAX_WRITES);
            assert!(writes.iter().all(|write| write.column < 1024));
        }
    }
    let region = Region::build(&config, (0, 0));
    let survey =
        Survey::new(&config, &region, &ids, I64Vec2::ZERO, &[]).unwrap();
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
