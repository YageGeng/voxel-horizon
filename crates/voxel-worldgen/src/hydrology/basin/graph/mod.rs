//! Component outlets, minimax drainage trees and constrained water surfaces.

mod profile;
mod routing;

use super::{
    Basin, Mark, Point, domain,
    footprint::{Channel, Footprint},
};
use crate::hash::ColumnHash;
use crate::hydrology::{Landform, WaterBody};
use crate::hydrology::{WORLD_BOTTOM, WORLD_TOP};
use routing::Routing;
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, BinaryHeap, HashMap};
use typed_builder::TypedBuilder;

const NEIGHBORS: [Point; 4] = [(-1, 0), (0, -1), (0, 1), (1, 0)];
const START_AREA: u16 = 9;

/// A land or sea anchor inside its owning coarse cell.
#[derive(Clone, Copy)]
struct Node {
    anchor: Point,
    land: Landform,
}

/// Terminal geometry stays within the clipped component or enters an actual ocean column.
enum Terminal {
    Sea(Point),
    Lake(Footprint),
}

/// The root of one component and its maximum admissible outlet elevation.
struct Outlet {
    root: Point,
    level: i32,
    terminal: Terminal,
}

/// A reach holds its sampled bed across retries and the bank limits of its current wet neighbors.
#[derive(TypedBuilder)]
struct Reach {
    shape: Footprint,
    banks: Vec<i32>,
    ground: Vec<i32>,
    rim_tiles: Vec<Point>,
    limits: BankLimits,
}

/// The lowest bank along the reach and the two caps shared at its junctions.
#[derive(Default)]
struct BankLimits {
    minimum: i32,
    head: i32,
    tail: i32,
}

/// Shared terrain and sampling state for the finite construction of one basin.
#[derive(TypedBuilder)]
pub(super) struct Planner<F> {
    seed: i32,
    sea: i32,
    perched: bool,
    raw: F,
    nodes: BTreeMap<Point, Node>,
    samples: HashMap<Point, Landform>,
}

impl<F: Fn(Point) -> Landform> Planner<F> {
    /// Clips the site influence to the world before sampling and assigning coarse cells.
    pub(super) fn new(seed: i32, owner: Point, sea: i32, raw: F) -> Self {
        let site = domain::site(seed, owner);
        let bound =
            |v: i64| v.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
        let mut nodes = BTreeMap::new();
        // A cell's own jittered site is never more than sqrt(2)*384 blocks from its center.
        for cx in bound(site.0 - 544).div_euclid(32)
            ..=bound(site.0 + 544).div_euclid(32)
        {
            for cz in bound(site.1 - 544).div_euclid(32)
                ..=bound(site.1 + 544).div_euclid(32)
            {
                if domain::owner(seed, cx * 32, cz * 32) != owner {
                    continue;
                }
                let hash = ColumnHash::new(seed, cx, cz, 0x6365_6c6c).0;
                let anchor = (
                    cx * 32 + 12 + (hash % 9) as i32,
                    cz * 32 + 12 + ((hash >> 8) % 9) as i32,
                );
                let original = raw(anchor);
                let mut chosen = Node {
                    anchor,
                    land: original,
                };
                // Sea nodes only serve as terminal anchors; terrain probes can refine dry knots alone.
                if original.water.is_some() {
                    nodes.insert((cx, cz), chosen);
                    continue;
                }
                // Move a knot toward nearby valley terrain while preserving the coast classification of its coarse cell.
                for (dx, dz) in [
                    (-4, 0),
                    (4, 0),
                    (0, -4),
                    (0, 4),
                    (-4, -4),
                    (4, 4),
                    (-4, 4),
                    (4, -4),
                ] {
                    let point = (anchor.0 + dx, anchor.1 + dz);
                    let land = raw(point);
                    if land.water.is_none() && land.height < chosen.land.height
                    {
                        chosen = Node {
                            anchor: point,
                            land,
                        };
                    }
                }
                nodes.insert((cx, cz), chosen);
            }
        }
        Self::builder()
            .seed(seed)
            .sea(sea)
            .perched(
                ColumnHash::new(seed, owner.0, owner.1, 0x7461_726e)
                    .0
                    .is_multiple_of(3),
            )
            .raw(raw)
            .nodes(nodes)
            .samples(HashMap::new())
            .build()
    }

    /// Memoizes the few original terrain columns needed along candidate shorelines.
    fn sample(&mut self, p: Point) -> Landform {
        *self.samples.entry(p).or_insert_with(|| (self.raw)(p))
    }

    /// Flood-fills clipped land without crossing an ocean or a watershed divide.
    pub(super) fn populate(&mut self, basin: &mut Basin) {
        let mut land: BTreeSet<_> = self
            .nodes
            .iter()
            .filter(|(_, n)| n.land.water.is_none())
            .map(|(&p, _)| p)
            .collect();
        while let Some(first) = land.pop_first() {
            let mut frontier = vec![first];
            let mut component = Vec::new();
            while let Some(p) = frontier.pop() {
                component.push(p);
                for d in NEIGHBORS {
                    let next = (p.0 + d.0, p.1 + d.1);
                    if land.remove(&next) {
                        frontier.push(next);
                    }
                }
            }
            if component.len() < usize::from(START_AREA) {
                continue;
            }
            for outlet in self.outlets(&component) {
                if self.drain(basin, &outlet) {
                    break;
                }
            }
        }
    }

    /// Checks the complete exterior, treating established ocean water as a shared sea-level constraint.
    fn bank(&mut self, shape: &Footprint) -> (i32, bool) {
        let mut level = i32::MAX;
        let mut sea = false;
        shape.rim(|p| {
            let land = self.sample(p);
            let cap = if let Some((_, water)) = land.water {
                sea = true;
                water
            } else {
                land.height
            };
            level = level.min(cap);
        });
        (level, sea)
    }

    /// Ranks every coastal entry deterministically, or fits a lake inside a landlocked component.
    fn outlets(&mut self, component: &[Point]) -> Vec<Outlet> {
        let mut coast = Vec::new();
        for &cell in component {
            let node = *self
                .nodes
                .get(&cell)
                .expect("component cells are land nodes");
            for d in NEIGHBORS {
                if let Some(next) =
                    self.nodes.get(&(cell.0 + d.0, cell.1 + d.1))
                    && next.land.water.is_some()
                {
                    coast.push((
                        node.land.height.abs_diff(self.sea),
                        cell,
                        next.anchor,
                    ));
                }
            }
            // The center samples can miss the coastline inside a coarse cell.
            for (dx, dz) in [(7, 7), (7, 24), (24, 7), (24, 24)] {
                let p = (cell.0 * 32 + dx, cell.1 * 32 + dz);
                if self.sample(p).water.is_some() {
                    coast.push((node.land.height.abs_diff(self.sea), cell, p));
                }
            }
        }
        if coast.is_empty() {
            return self.lake_outlet(component).into_iter().collect();
        }
        // A sea outside the playable span cannot supply a river mouth.
        if !(WORLD_BOTTOM + 1..=WORLD_TOP).contains(&self.sea) {
            return Vec::new();
        }
        coast.sort_unstable();
        coast.dedup();
        coast
            .into_iter()
            .map(|(_, root, mouth)| Outlet {
                root,
                level: self.sea,
                terminal: Terminal::Sea(mouth),
            })
            .collect()
    }

    /// Ranks lake sites only after ruling out coastal outlets for this component.
    fn lake_outlet(&mut self, component: &[Point]) -> Option<Outlet> {
        let mut lakes = Vec::new();
        let target = self.sea.saturating_add(14);
        for &cell in component {
            let node = self
                .nodes
                .get(&cell)
                .expect("component cells are land nodes");
            if node.land.height <= WORLD_BOTTOM
                || !(-1..=1).all(|x| {
                    (-1..=1).all(|z| {
                        self.nodes
                            .get(&(cell.0 + x, cell.1 + z))
                            .is_some_and(|n| n.land.water.is_none())
                    })
                })
            {
                continue;
            }
            // Where a high bench exists, favour a broad upland catchment around a locally lower lip.
            let upland = self.perched && node.land.height >= target;
            let neighbors = if upland {
                (-3..=3)
                    .flat_map(|x| {
                        (-3..=3).map(move |z| (cell.0 + x, cell.1 + z))
                    })
                    .filter(|p| {
                        self.nodes
                            .get(p)
                            .is_some_and(|n| n.land.height >= target)
                    })
                    .count()
            } else {
                0
            };
            lakes.push((!upland, Reverse(neighbors), node.land.height, cell));
        }
        lakes.sort_unstable();
        for (lowland, _, _, root) in lakes {
            let node = *self
                .nodes
                .get(&root)
                .expect("lake candidate is a land node");
            let hash =
                ColumnHash::new(self.seed, root.0, root.1, 0x6c61_6b65).0;
            let shape = Footprint::lake(node.anchor, hash);
            let (bank, wet) = self.bank(&shape);
            let ceiling = bank.min(node.land.height);
            if wet
                || ceiling <= WORLD_BOTTOM
                || (!lowland && bank <= self.sea.saturating_add(5))
            {
                continue;
            }
            // Even the shallowest lake needs a bed inside the world and a waterline contained by its rim.
            let level = bank
                .saturating_sub(if lowland { 2 } else { 5 })
                .clamp(WORLD_BOTTOM + 1, ceiling);
            return Some(Outlet {
                root,
                level,
                terminal: Terminal::Lake(shape),
            });
        }
        None
    }

    /// Ranks bounded midpoint offsets by excavation and their distance above the neighboring valley floor.
    fn bends(&mut self, curve: Channel, floor: i32) -> [i32; 3] {
        let mut options = [(0i64, 0i32), (0, -5), (0, 5)];
        for (cost, bend) in &mut options {
            for t in [0.25, 0.5, 0.75] {
                let off = curve.offset(t, *bend).round().as_ivec2();
                let land = self.sample((
                    curve.a.0.saturating_add(off.x),
                    curve.a.1.saturating_add(off.y),
                ));
                let elevation =
                    i64::from(land.water.map_or(land.height, |w| w.1));
                *cost += elevation + 5 * (i64::from(floor) - elevation).max(0);
            }
            *cost = (*cost) * 2 + i64::from(bend.abs() / 3);
        }
        options.sort_by_key(|o| o.0);
        options.map(|o| o.1)
    }

    /// Samples the bed and records which ownership tiles can affect this reach's exterior.
    fn reach(&mut self, shape: Footprint, length: i32) -> Reach {
        let mut rim_tiles = Vec::new();
        shape.rim(|point| {
            let tile = (point.0.div_euclid(32), point.1.div_euclid(32));
            if !rim_tiles.contains(&tile) {
                rim_tiles.push(tile);
            }
        });
        let mut ground = vec![WORLD_BOTTOM; length.unsigned_abs() as usize + 1];
        shape.centers(|p, t| {
            let raw = self.sample(p);
            let bed = ground
                .get_mut(t.clamp(0, length).unsigned_abs() as usize)
                .expect("station clamped to the sampled reach");
            *bed = (*bed).max(raw.water.map_or(raw.height, |w| w.1));
        });
        Reach::builder()
            .shape(shape)
            .banks(vec![i32::MAX; ground.len()])
            .ground(ground)
            .rim_tiles(rim_tiles)
            .limits(BankLimits::default())
            .build()
    }

    /// Routes across the cheapest sampled pass; diagonal passes require both intervening tiles to be in the land component.
    fn tree(&mut self, root: Point, floor: i32) -> Vec<(Point, Point)> {
        let Some(source) = self.nodes.get(&root) else {
            return Vec::new();
        };
        let mut queue =
            BinaryHeap::from([Reverse((source.land.height, 0, root, root))]);
        let mut order = Vec::new();
        let mut settled = BTreeSet::new();
        while let Some(Reverse((saddle, distance, p, parent))) = queue.pop() {
            if !settled.insert(p) {
                continue;
            }
            order.push((p, parent));
            let Some(&from) = self.nodes.get(&p) else {
                continue;
            };
            for (dx, dz) in [
                (-1, -1),
                (-1, 0),
                (-1, 1),
                (0, -1),
                (0, 1),
                (1, -1),
                (1, 0),
                (1, 1),
            ] {
                let q = (p.0 + dx, p.1 + dz);
                let Some(&to) = self.nodes.get(&q) else {
                    continue;
                };
                if settled.contains(&q)
                    || to.land.water.is_some()
                    || to.land.height < floor
                {
                    continue;
                }
                if dx != 0
                    && dz != 0
                    && [(p.0 + dx, p.1), (p.0, p.1 + dz)].iter().any(|n| {
                        self.nodes.get(n).is_none_or(|s| s.land.water.is_some())
                    })
                {
                    continue;
                }
                let curve = Channel::direct(from.anchor, to.anchor);
                let mid = curve.offset(0.5, 0).round().as_ivec2();
                let pass =
                    self.sample((from.anchor.0 + mid.x, from.anchor.1 + mid.y));
                if pass.water.is_some() || pass.height < floor.saturating_sub(3)
                {
                    continue;
                }
                let climb = (from.land.height - to.land.height).max(0)
                    + (pass.height - from.land.height.max(to.land.height))
                        .max(0);
                let length = if dx != 0 && dz != 0 { 45 } else { 32 };
                queue.push(Reverse((
                    saddle.max(to.land.height).max(pass.height),
                    distance + length + climb * 6,
                    q,
                    p,
                )));
            }
        }
        order
    }

    /// Solves one candidate without publishing edits until the whole surviving network is feasible.
    fn drain(&mut self, basin: &mut Basin, outlet: &Outlet) -> bool {
        let order = self.tree(outlet.root, outlet.level);
        let mut route = Routing::new(self, outlet, &order);
        let mut dirty = (0..order.len()).collect();
        loop {
            let banks = route.refresh_geometry(self, &dirty);
            route.refresh_banks(self, &banks);
            match route.solve() {
                Ok(profiles) => {
                    if matches!(outlet.terminal, Terminal::Sea(_))
                        && !route.reaches.contains_key(&0)
                    {
                        return false;
                    }
                    route.publish(basin, profiles, |p| self.sample(p));
                    return true;
                },
                Err(failed) => dirty = route.retry(&failed),
            }
        }
    }
}

#[cfg(test)]
mod tests;
