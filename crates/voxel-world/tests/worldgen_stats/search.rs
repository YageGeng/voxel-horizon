//! Dry-land estimates to actual surface nuggets, independent of the chunk sample.
use super::{SEEDS, Survey, selected_seed, shipped_rules};
use bevy::math::{IVec2, IVec3};
use std::collections::{BTreeMap, HashMap, VecDeque};
use voxel_block::BlockId;

/// A clue can be visible across water or under a low branch even if the player cannot reach it.
#[derive(Default)]
struct WalkMap<'a> {
    dry: HashMap<IVec2, i32>,
    nuggets: HashMap<IVec2, (i32, &'a str)>,
}

impl WalkMap<'_> {
    /// Locate the closest nugget without requiring a route.
    fn nearest(&self, start: IVec2) -> Option<(IVec2, i32)> {
        // Integer squared distance makes the winner independent of rounding and hash order.
        self.nuggets
            .keys()
            .map(|&p| (p, (p - start).length_squared()))
            .min_by_key(|(p, d2)| (*d2, p.x, p.y))
    }

    /// Find the shortest cardinal path to a standing column with a nugget.
    fn reachable(&mut self, start: IVec2) -> Option<(IVec2, usize)> {
        // Removal marks a column visited only once it has a legal incoming edge.
        let mut queue = VecDeque::from([(start, self.dry.remove(&start)?, 0)]);
        while let Some((p, y, steps)) = queue.pop_front() {
            if self.nuggets.contains_key(&p) {
                return Some((p, steps));
            }
            for delta in [IVec2::NEG_X, IVec2::NEG_Y, IVec2::Y, IVec2::X] {
                let next = p + delta;
                if let Some(&height) = self.dry.get(&next)
                    && height.abs_diff(y) <= 1
                {
                    self.dry.remove(&next);
                    queue.push_back((next, height, steps + 1));
                }
            }
        }
        None
    }

    /// Describe both targets from the same immutable nugget list after searching the dry graph.
    fn distances(&mut self, start: IVec2) -> String {
        let Some((nearest, d2)) = self.nearest(start) else {
            return "nearest=none steps=none".to_owned();
        };
        let reachable = self.reachable(start);
        let describe = |p| {
            let &(y, name) = self.nuggets.get(&p).expect("sampled nugget");
            format!("{name}@{}", IVec3::new(p.x, y, p.y))
        };
        let route = match reachable {
            Some((p, steps)) => {
                assert!(
                    steps
                        >= (p - start).abs().element_sum().cast_unsigned()
                            as usize
                );
                format!("reachable={} steps={steps}", describe(p))
            },
            None => "steps=unreachable".to_owned(),
        };
        format!(
            "nearest={} d2={d2} distance={:.6} {route}",
            describe(nearest),
            f64::from(d2).sqrt()
        )
    }
}

impl Survey<'_> {
    /// Survey all 513 by 513 actual ground columns before selecting either distance.
    fn walk(&self) -> String {
        const RADIUS: i32 = 256;
        let start = IVec2::new(self.spawn.x, self.spawn.z);
        let config = self.terrain.config();
        // Only the ten registered metal nuggets count. Loose rocks and other cutouts do not.
        let metals: HashMap<_, _> = config
            .ores
            .iter()
            .filter_map(|ore| {
                let block = self
                    .blocks
                    .block_by_id(ore.nugget.as_ref()?)
                    .expect("nugget");
                Some((self.blocks.default_state(block), ore.block.path()))
            })
            .collect();
        assert_eq!(metals.len(), 10);
        let mut map = WalkMap::default();
        let mut read = self.reader();
        let mut water = 0;
        let mut blocked = 0;
        let mut minerals = BTreeMap::new();
        for z in start.y - RADIUS..=start.y + RADIUS {
            for x in start.x - RADIUS..=start.x + RADIUS {
                let surface = self.terrain.surface_at(x, z);
                let feet = IVec3::new(x, surface.ground + 1, z);
                let p = IVec2::new(x, z);
                let id = read(feet);
                // A real nugget still counts for straight-line distance under a low canopy.
                if let Some(&name) = metals.get(&id) {
                    assert!(
                        surface.water.is_none(),
                        "submerged nugget at {feet}"
                    );
                    map.nuggets.insert(p, (feet.y, name));
                    *minerals.entry(name).or_insert(0_usize) += 1;
                }
                if surface.water.is_some() {
                    water += 1;
                } else if self.obstruction(feet, &mut read).is_some() {
                    blocked += 1;
                } else {
                    map.dry.insert(p, feet.y);
                }
            }
        }
        assert_eq!(map.dry.get(&start), Some(&self.spawn.y));
        let dry = map.dry.len();
        assert_eq!(dry + water + blocked, 513 * 513);
        let distances = map.distances(start);
        format!(
            "seed={} spawn={} dry={dry} water={water} blocked={blocked} nuggets={} {distances} minerals={minerals:?}",
            config.seed,
            self.spawn,
            map.nuggets.len(),
        )
    }
}

/// Ground clues do not obstruct a player, but water, a missing floor and a low roof do.
#[test]
fn walking_checks_support_and_body_clearance() {
    let rules = shipped_rules();
    let survey = Survey::new(&rules, selected_seed().unwrap_or(20_261_128));
    let feet = survey.spawn;
    let rock = survey.blocks.state_by_name("granite_raw").unwrap();
    let nugget = survey
        .blocks
        .state_by_name("ground_malachite_nugget")
        .unwrap();
    let water = survey.blocks.state_by_name("water[level=0]").unwrap();
    let air = BlockId::AIR;
    for (below, ankle, head, blocked) in [
        (rock, nugget, air, None),
        (air, nugget, air, Some(feet - IVec3::Y)),
        (rock, water, air, Some(feet)),
        (rock, nugget, rock, Some(feet + IVec3::Y)),
    ] {
        let mut read = |p: IVec3| match p.y - feet.y {
            -1 => below,
            0 => ankle,
            1 => head,
            _ => air,
        };
        assert_eq!(survey.obstruction(feet, &mut read), blocked);
    }
}

/// Two water gaps isolate the nearer target. Only a one-block step allows the longer path.
#[test]
fn walking_respects_water_and_step_height() {
    let start = IVec2::ZERO;
    let near = IVec2::new(2, 0);
    let far = IVec2::new(0, 3);
    for step in [1, 2] {
        let mut map = WalkMap::default();
        // The missing (1, 0) and (1, 1) are water. Diagonals must not bypass the gaps.
        for p in [start, near, IVec2::Y, IVec2::ONE + IVec2::Y] {
            map.dry.insert(p, 10);
        }
        map.dry.insert(2 * IVec2::Y, 10 + step);
        map.dry.insert(far, 10);
        assert_eq!(map.distances(start), "nearest=none steps=none");
        for p in [far, near] {
            map.nuggets.insert(p, (10, "ore_malachite"));
        }
        assert_eq!(map.nearest(start), Some((near, 4)));
        assert_eq!(map.reachable(start), (step == 1).then_some((far, 3)));
    }
}

/// Separate absent nuggets from unreachable ones in the eight cold worlds.
#[test]
#[ignore = "release survey of eight 513 by 513 surface grids"]
fn geology_walk_cost() {
    let rules = shipped_rules();
    let mut absent = Vec::new();
    let mut unreachable = Vec::new();
    for seed in SEEDS {
        let report = Survey::new(&rules, seed).walk();
        assert!(!report.is_empty(), "missing walk report for {seed}");
        println!("{report}");
        if report.contains("nearest=none") {
            absent.push(seed);
        } else if report.contains("steps=unreachable") {
            unreachable.push(seed);
        }
    }
    println!("no_nugget={absent:?} unreachable={unreachable:?}");
}
