//! Retry state for one drainage tree, including runoff, wet coverage and sampled reaches.

use super::{
    BankLimits, Basin, Channel, Footprint, Landform, Mark, Node, Outlet,
    Planner, Point, Reach, START_AREA, Terminal, WaterBody,
    profile::RiverProfile,
};
use glam::Vec2;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use typed_builder::TypedBuilder;

/// A tree station retains its surviving drainage area and the tangent shared by incident curves.
#[derive(TypedBuilder)]
struct Station {
    cell: Point,
    node: Node,
    parent: usize,
    #[builder(default)]
    children: Vec<usize>,
    #[builder(default = 1)]
    area: u16,
    #[builder(default)]
    variant: usize,
    #[builder(default)]
    tangent: Vec2,
}

impl Station {
    /// Converts the surviving runoff into the radius used to rasterize this channel.
    fn radius(&self) -> Option<i32> {
        match self.area {
            n if n < START_AREA => None,
            9..=17 => Some(1),
            18..=35 => Some(2),
            36..=71 => Some(3),
            72..=143 => Some(4),
            _ => Some(5),
        }
    }
}

/// All retries of an outlet share the same tree, active reach geometry and combined wet-column counts.
#[derive(TypedBuilder)]
pub(super) struct Routing<'a> {
    outlet: &'a Outlet,
    stations: Vec<Station>,
    #[builder(default)]
    pub(super) reaches: BTreeMap<usize, Reach>,
    #[builder(default)]
    wet: HashMap<Point, u16>,
}

#[expect(
    clippy::indexing_slicing,
    reason = "station IDs are offsets in the immutable downstream-first tree and its parallel level vector"
)]
impl<'a> Routing<'a> {
    /// Indexes the downstream-first tree once and accumulates each station's original runoff.
    pub(super) fn new<F>(
        planner: &Planner<F>,
        outlet: &'a Outlet,
        order: &[(Point, Point)],
    ) -> Self {
        let mut indices = HashMap::new();
        let mut stations: Vec<Station> = Vec::with_capacity(order.len());
        for (index, &(cell, downstream)) in order.iter().enumerate() {
            indices.insert(cell, index);
            let parent = *indices
                .get(&downstream)
                .expect("parent precedes its child in the tree");
            if parent != index {
                stations[parent].children.push(index);
            }
            stations.push(
                Station::builder()
                    .cell(cell)
                    .node(
                        *planner
                            .nodes
                            .get(&cell)
                            .expect("tree contains only planner nodes"),
                    )
                    .parent(parent)
                    .build(),
            );
        }
        for index in (1..stations.len()).rev() {
            let area = stations[index].area;
            let parent = stations[index].parent;
            stations[parent].area += area;
        }
        let mut route =
            Self::builder().outlet(outlet).stations(stations).build();
        for i in 0..route.stations.len() {
            route.stations[i].tangent = route.tangent(i);
        }
        if let Terminal::Lake(lake) = &outlet.terminal {
            lake.wet(|p, _, _| {
                *route.wet.entry(p).or_default() += 1;
            });
        }
        route
    }

    /// Selects the shared confluence tangent with the same area and coordinate tie-break as runoff accumulation.
    fn tangent(&self, id: usize) -> Vec2 {
        let station = &self.stations[id];
        let dest = self.destination(id);
        let outgoing = Channel::direct(station.node.anchor, dest).tangents[0];
        let incoming = station
            .children
            .iter()
            .map(|&i| &self.stations[i])
            .filter(|child| child.area > 0)
            .max_by_key(|child| (child.area, child.cell))
            .map_or(outgoing, |child| {
                Channel::direct(child.node.anchor, station.node.anchor).tangents
                    [0]
            });
        (incoming * 0.45 + outgoing * 0.55).normalize_or_zero()
    }

    /// Extends the root's reach to its sea entry and all other reaches to their downstream anchor.
    fn destination(&self, id: usize) -> Point {
        if id == 0
            && let Terminal::Sea(mouth) = self.outlet.terminal
        {
            return mouth;
        }
        self.stations[self.stations[id].parent].node.anchor
    }

    /// Creates just the requested curve, using a straight fallback after all three ranked bends fail.
    fn geometry<F: Fn(Point) -> Landform>(
        &self,
        planner: &mut Planner<F>,
        id: usize,
    ) -> Option<Reach> {
        let station = &self.stations[id];
        let radius = station.radius()?;
        if id == 0 && matches!(self.outlet.terminal, Terminal::Lake(_)) {
            return None;
        }
        let mut curve =
            Channel::direct(station.node.anchor, self.destination(id));
        let chord = curve.tangents[0];
        let mut bend = 0;
        if station.variant < 3 {
            curve.tangents =
                [station.tangent, self.stations[station.parent].tangent];
            // A tributary entering a trunk from behind keeps its own arrival direction instead of folding back.
            for tangent in &mut curve.tangents {
                if tangent.dot(chord) < 0.18 {
                    *tangent = (*tangent + chord).normalize_or(chord);
                }
            }
            bend = planner
                .bends(curve, self.outlet.level)
                .get(station.variant)
                .copied()
                .expect("three ranked bend variants");
        }
        let length = (curve.a.0 - curve.b.0)
            .abs()
            .max((curve.a.1 - curve.b.1).abs());
        Some(planner.reach(Footprint::channel(curve, radius, bend), length))
    }

    /// Replaces changed footprints and finds surviving rims intersecting the net change to wet coverage.
    pub(super) fn refresh_geometry<F: Fn(Point) -> Landform>(
        &mut self,
        planner: &mut Planner<F>,
        dirty: &BTreeSet<usize>,
    ) -> BTreeSet<usize> {
        let initial = self.reaches.is_empty();
        let mut banks = BTreeSet::new();
        let mut changed = HashSet::new();
        // A removal followed by an insertion at the same column cancels. Shared wet columns stay covered.
        let mut toggle = |p| {
            if !initial && !changed.insert(p) {
                changed.remove(&p);
            }
        };
        for &id in dirty {
            if let Some(old) = self.reaches.remove(&id) {
                old.shape.wet(|p, _, _| {
                    let count = self
                        .wet
                        .get_mut(&p)
                        .expect("cached reach contributes to wet coverage");
                    *count -= 1;
                    if *count == 0 {
                        self.wet.remove(&p);
                        toggle(p);
                    }
                });
            }
            if let Some(reach) = self.geometry(planner, id) {
                reach.shape.wet(|p, _, _| {
                    let count = self.wet.entry(p).or_default();
                    if *count == 0 {
                        toggle(p);
                    }
                    *count += 1;
                });
                self.reaches.insert(id, reach);
                banks.insert(id);
            }
        }
        if !changed.is_empty() {
            let tiles: HashSet<_> = changed
                .iter()
                .map(|p| (p.0.div_euclid(32), p.1.div_euclid(32)))
                .collect();
            for (&id, reach) in &self.reaches {
                if !dirty.contains(&id)
                    && reach.rim_tiles.iter().any(|tile| tiles.contains(tile))
                {
                    let mut intersects = false;
                    reach.shape.rim(|p| {
                        intersects = intersects || changed.contains(&p)
                    });
                    if intersects {
                        banks.insert(id);
                    }
                }
            }
        }
        banks
    }

    /// Resamples only the exterior constraints invalidated by changed geometry or neighboring water.
    pub(super) fn refresh_banks<F: Fn(Point) -> Landform>(
        &mut self,
        planner: &mut Planner<F>,
        ids: &BTreeSet<usize>,
    ) {
        for id in ids {
            self.reaches
                .get_mut(id)
                .expect("dirty bank belongs to a live reach")
                .refresh_banks(planner, &self.wet);
        }
    }

    /// Advances failed bends, removing exhausted subtrees and updating runoff only along their downstream paths.
    pub(super) fn retry(
        &mut self,
        failed: &BTreeSet<usize>,
    ) -> BTreeSet<usize> {
        let mut dirty = BTreeSet::new();
        let mut confluences = BTreeSet::new();
        for &id in failed {
            let area = self.stations[id].area;
            if area == 0 {
                continue;
            }
            if self.stations[id].variant < 3 {
                self.stations[id].variant += 1;
                dirty.insert(id);
                continue;
            }
            let mut upstream = vec![id];
            while let Some(i) = upstream.pop() {
                let station = &mut self.stations[i];
                if station.area == 0 {
                    continue;
                }
                if station.radius().is_some() {
                    dirty.insert(i);
                }
                station.area = 0;
                upstream.extend(&station.children);
            }
            let mut i = id;
            while i != 0 {
                i = self.stations[i].parent;
                let station = &mut self.stations[i];
                let radius = station.radius();
                station.area -= area;
                if radius != station.radius() {
                    dirty.insert(i);
                }
                confluences.insert(i);
            }
        }
        // A new primary tributary changes both ends of the junction, including incoming sibling curves.
        for i in confluences {
            let tangent = self.tangent(i);
            if self.stations[i].tangent != tangent {
                self.stations[i].tangent = tangent;
                for &reach in
                    std::iter::once(&i).chain(&self.stations[i].children)
                {
                    let station = &self.stations[reach];
                    if station.variant < 3 && station.radius().is_some() {
                        dirty.insert(reach);
                    }
                }
            }
        }
        dirty
    }

    /// Propagates the cached bank constraints through shared junctions, then checks grades downstream first.
    pub(super) fn solve(
        &self,
    ) -> Result<Vec<(usize, RiverProfile<'_>)>, BTreeSet<usize>> {
        let floor = self.outlet.level;
        let mut levels: Vec<_> = self
            .stations
            .iter()
            .map(|s| s.node.land.height.max(floor))
            .collect();
        let mut failed = BTreeSet::new();
        for (&id, reach) in &self.reaches {
            if reach.limits.minimum < floor {
                failed.insert(id);
                continue;
            }
            let parent = self.stations[id].parent;
            levels[id] = levels[id].min(reach.limits.head);
            levels[parent] = levels[parent].min(reach.limits.tail);
        }
        if !failed.is_empty() {
            return Err(failed);
        }
        let Some(root) = levels.first_mut() else {
            return Ok(Vec::new());
        };
        *root = floor;
        for (&id, reach) in self.reaches.iter().rev() {
            let parent = self.stations[id].parent;
            if parent != id {
                levels[parent] =
                    levels[parent].min(levels[id]).min(reach.limits.minimum);
            }
        }
        let mut profiles = Vec::with_capacity(self.reaches.len());
        for (&id, reach) in &self.reaches {
            let parent = self.stations[id].parent;
            let lakeside = parent == 0
                && matches!(self.outlet.terminal, Terminal::Lake(_));
            let profile = RiverProfile::new(
                reach,
                levels[id],
                levels[parent],
                if lakeside { 27 } else { 6 },
            );
            levels[id] = *profile.levels.first().expect("nonempty reach");
            if !profile.fits_terrain() {
                failed.insert(id);
            }
            profiles.push((id, profile));
        }
        if failed.is_empty() {
            Ok(profiles)
        } else {
            Err(failed)
        }
    }

    /// Publishes accepted profiles in stable cell order before stamping the terminal lake over its inlets.
    pub(super) fn publish(
        &self,
        basin: &mut Basin,
        mut profiles: Vec<(usize, RiverProfile<'_>)>,
        mut raw: impl FnMut(Point) -> Landform,
    ) {
        profiles.sort_unstable_by_key(|&(i, _)| self.stations[i].cell);
        for (id, profile) in profiles {
            let depth = if self.stations[id].area >= 64 { 5 } else { 3 };
            profile.carve(basin, depth, &mut raw);
        }
        if let Terminal::Lake(lake) = &self.outlet.terminal {
            lake.rim(|p| basin.stamp(p, Mark::Shore));
            lake.wet(|p, _, side| {
                basin.stamp(
                    p,
                    Mark::Wet(
                        WaterBody::Lake,
                        self.outlet.level as i16,
                        (1 + side / 2).min(8).unsigned_abs() as u8,
                    ),
                )
            });
        }
    }
}

impl Reach {
    /// Finds the exposed bank at each station and caches the reductions used by the junction solver.
    pub(super) fn refresh_banks<F: Fn(Point) -> Landform>(
        &mut self,
        planner: &mut Planner<F>,
        wet: &HashMap<Point, u16>,
    ) {
        self.banks.fill(i32::MAX);
        let length = self.banks.len() as i32 - 1;
        self.shape.banks(|point, t| {
            if !wet.contains_key(&point) {
                let land = planner.sample(point);
                let cap = self
                    .banks
                    .get_mut(t.clamp(0, length).unsigned_abs() as usize)
                    .expect("station clamped to the sampled reach");
                *cap = (*cap).min(land.water.map_or(land.height, |w| w.1));
            }
        });
        let owned =
            self.rim_tiles.iter().all(|p| planner.nodes.contains_key(p));
        self.limits = BankLimits {
            // An exterior crossing the watershed divide invalidates this route at every playable outlet level.
            minimum: if owned {
                *self.banks.iter().min().expect("nonempty reach")
            } else {
                i32::MIN
            },
            head: *self.banks.iter().take(7).min().expect("nonempty reach"),
            tail: *self
                .banks
                .iter()
                .rev()
                .take(7)
                .min()
                .expect("nonempty reach"),
        };
    }
}

#[cfg(test)]
mod tests;
