//! A bounded, resumable local A*. Every accepted edge has a matching physical sweep.

use super::*;
use crate::{ChunkRevision, ReadVoxels, WorldView};
use std::{cmp::Reverse, collections::BinaryHeap};
use voxel_physics::{
    PLAYER_FIXED_DT, PlayerMotion, SolidQuery, Sweep, VoxelCollider,
};

const DIRECTIONS: [IVec2; 4] = [IVec2::NEG_X, IVec2::NEG_Y, IVec2::Y, IVec2::X];

/// A rescue has no guessed destination. Expanding in cost order finds the nearest safe bank.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Goal {
    Land(Vec3),
    Shore,
}

/// Quantize support heights independently of collision skin and keep water states distinct.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
struct Node {
    cell: [i32; 3],
    water: Water,
}

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(super) enum Water {
    Dry,
    Wade,
    Swim,
}

impl Node {
    /// Store model heights in 1/1024 units so steps and slab tops never alias.
    fn at(p: Vec3, water: Water) -> Self {
        Self {
            cell: [
                p.x.floor() as i32,
                ((p.y - Sweep::SKIN) * 1024.).round() as i32,
                p.z.floor() as i32,
            ],
            water,
        }
    }

    /// Plan through cell centers, leaving a physical skin above the real support.
    fn feet(self) -> Vec3 {
        let [x, y, z] = self.cell;
        Vec3::new(
            x as f32 + 0.5,
            y as f32 / 1024. + Sweep::SKIN,
            z as f32 + 0.5,
        )
    }

    /// Manhattan distance stays admissible for four-connected edges and positive terrain costs.
    fn estimate(self, goal: Goal) -> u32 {
        let Goal::Land(point) = goal else { return 0 };
        let [x, _, z] = self.cell;
        10 * (x.abs_diff(point.x.floor() as i32)
            + z.abs_diff(point.z.floor() as i32))
    }
}

/// Conservative chunk dependencies include overhangs, flow neighbors and the water surface scan.
#[derive(Default)]
struct Footprint(Vec<(ChunkPos, Entity, ChunkRevision)>);

impl Footprint {
    /// A reloaded column with the same revision still represents different installed geometry.
    fn current(&self, terrain: &AnimalTerrain<'_, '_>) -> bool {
        self.0.iter().all(|&(pos, entity, revision)| {
            terrain.map.0.get(&pos) == Some(&entity)
                && terrain.map.0.ready(pos.0.xz())
                && terrain.revisions.get(entity) == Ok(&revision)
        })
    }

    /// Cover both endpoints and the complete swept volume before testing a neighbor.
    fn include(
        &mut self,
        terrain: &AnimalTerrain<'_, '_>,
        from: Vec3,
        to: Vec3,
    ) -> bool {
        let low = from.min(to).floor().as_ivec3() - IVec3::new(1, 3, 1);
        let high = from.max(to).floor().as_ivec3() + IVec3::new(1, 19, 1);
        let lo = ChunkPos::from_world(low).0.0;
        let hi = ChunkPos::from_world(high).0.0;
        for x in lo.x..=hi.x {
            for z in lo.z..=hi.z {
                // Only the conservative halo can exceed the world. Actual bodies,
                // landing surfaces and jump samples are checked independently.
                for y in
                    lo.y.max(ChunkPos::MIN_Y)..=hi.y.min(ChunkPos::MAX_Y - 1)
                {
                    let pos = ChunkPos(IVec3::new(x, y, z));
                    if self.0.iter().any(|stamp| stamp.0 == pos) {
                        continue;
                    }
                    if !terrain.map.0.ready(pos.0.xz()) || self.0.len() == 32 {
                        return false;
                    }
                    let Some(&entity) = terrain.map.0.get(&pos) else {
                        return false;
                    };
                    let Ok(&revision) = terrain.revisions.get(entity) else {
                        return false;
                    };
                    self.0.push((pos, entity, revision));
                }
            }
        }
        true
    }
}

/// Movement samples skip player-specific systems and share the same local contact geometry.
pub(super) struct Travel<'a, 's> {
    pub(super) view: WorldView<'a, 's>,
    pub(super) kind: AnimalKind,
    pub(super) speed: f32,
}

impl Travel<'_, '_> {
    /// Reject a deep or suspended fluid layer even when it barely touches the torso.
    pub(super) fn water(&self, feet: Vec3) -> Water {
        let body = Animal::bounds_at(self.kind, feet);
        let contact = self.view.fluid_contact(body);
        if !contact.wet {
            return Water::Dry;
        }
        if self.kind == AnimalKind::Reedheron
            && contact.depth <= 0.4
            && contact.flow.y >= -0.01
            && self
                .view
                .fluid_surface(feet)
                .is_none_or(|surface| surface - feet.y <= 0.4)
            && VoxelCollider::new(&self.view)
                .sweep(body, Vec3::NEG_Y * 0.015)
                .blocked
                .y
        {
            return Water::Wade;
        }
        Water::Swim
    }

    /// Determine the actual top under the footprint, allowing a one-block rise or descent.
    fn support(&self, from: Vec3, to: Vec3, rescue: bool) -> Option<Node> {
        let cell = to.floor().as_ivec3();
        // At a cell center the whole torso fits in two air cells. A single full
        // support below them proves both dry clearance and height without repeating
        // those same reads in the general shape, separation and fluid queries.
        let stand = to.with_y(cell.y as f32 + Sweep::SKIN);
        if (to.xz() - cell.xz().as_vec2()) == Vec2::splat(0.5)
            && Animal::fits_world(self.kind, stand)
            && self.view.collision_boxes(cell - IVec3::Y) == [Aabb::FULL]
            && self.view.block(cell) == Some(voxel_block::BlockId::AIR)
            && self.view.block(cell + IVec3::Y)
                == Some(voxel_block::BlockId::AIR)
        {
            return Some(Node::at(stand, Water::Dry));
        }
        let mut top = f32::NEG_INFINITY;
        for y in -2..=1 {
            let owner = cell + IVec3::Y * y;
            for shape in self.view.collision_boxes(owner) {
                let surface = owner.y as f32 + shape.max.y;
                // A collision shape overhanging its owner is a barrier, even when a slab or
                // raised approach would put the top of a closed gate within stepping distance.
                if shape.max.y <= 1.
                    && surface - from.y <= 1.001
                    && shape.min.x <= 0.5
                    && shape.max.x >= 0.5
                    && shape.min.z <= 0.5
                    && shape.max.z >= 0.5
                {
                    top = top.max(surface);
                }
            }
        }
        let collider = VoxelCollider::new(&self.view);
        if top + 1.001 >= from.y {
            let feet = to.with_y(top + Sweep::SKIN);
            let body = Animal::bounds_at(self.kind, feet);
            if Animal::fits_world(self.kind, feet)
                && collider.separation(body) == Some(Vec3::ZERO)
            {
                let water = self.water(feet);
                if water != Water::Swim {
                    return Some(Node::at(feet, water));
                }
            }
        }
        if rescue {
            // Float along a continuous surface. Never plan a new entry into water from land.
            let surface = self
                .view
                .fluid_surface(to)
                .or_else(|| self.view.fluid_surface(to - Vec3::Y * 0.35))?;
            let feet = to.with_y(surface - 0.25);
            if Animal::fits_world(self.kind, feet)
                && (feet.y - from.y).abs() < 1.01
                && collider.separation(Animal::bounds_at(self.kind, feet))
                    == Some(Vec3::ZERO)
            {
                return Some(Node::at(feet, Water::Swim));
            }
        }
        None
    }

    /// Apply a fixed gravity step, clipping each axis and never snapping to a waypoint.
    pub(super) fn stride(
        &self,
        from: Vec3,
        horizontal: Vec3,
        vertical: f32,
        grounded: bool,
    ) -> (Sweep, f32) {
        let vertical = (vertical - PlayerMotion::GRAVITY * PLAYER_FIXED_DT)
            .max(-PlayerMotion::TERMINAL_SPEED);
        let delta = horizontal
            .clamp_length_max(self.speed * PLAYER_FIXED_DT)
            .with_y(vertical * PLAYER_FIXED_DT);
        let sweep = VoxelCollider::new(&self.view).sweep_with_step(
            Animal::bounds_at(self.kind, from),
            delta,
            if grounded {
                PlayerMotion::STEP_HEIGHT
            } else {
                0.
            },
        );
        (sweep, if sweep.blocked.y { 0. } else { vertical })
    }

    /// Approach to within a small dry margin of the face before using the fixed jump arc.
    /// Stopping the center half a block away leaves short, slow legs falling short.
    pub(super) fn takeoff(&self, from: Vec3, target: Vec3) -> Vec3 {
        let toward = (target - from).with_y(0.);
        let span = toward.abs().max_element();
        let stand_off = 0.5 + self.kind.size().x * 0.5 + 0.03;
        if span <= stand_off {
            return from;
        }
        from + toward * (1. - stand_off / span)
    }

    /// A shortcut is optional and only replaces a verified flat land route. Inspect every
    /// column touched by the swept square, allowing for the mover's axis-separated steps.
    pub(super) fn corridor(
        &self,
        terrain: &AnimalTerrain<'_, '_>,
        from: Vec3,
        to: Vec3,
        stats: &mut WildlifeStats,
    ) -> bool {
        if (from.y - to.y).abs() > 0.001
            || (from.y - from.y.round()).abs() > 0.001
        {
            return false;
        }
        let ray = voxel_physics::Ray {
            origin: from,
            dir: (to - from).with_y(0.),
        };
        let radius = self.kind.size().x * 0.5 + 4.8 * PLAYER_FIXED_DT;
        let low = (from.min(to).xz() - radius).floor().as_ivec2();
        let high = (from.max(to).xz() + radius).floor().as_ivec2();
        let y = from.y.round() as i32;
        let registry = terrain.reader.registry();
        for x in low.x..=high.x {
            for z in low.y..=high.y {
                // An unnormalized segment enters an expanded cell at a fraction in [0, 1].
                let cell = IVec3::new(x, y, z);
                let expanded = Aabb {
                    min: cell.as_vec3() - Vec3::splat(radius),
                    max: cell.as_vec3() + Vec3::splat(1. + radius),
                };
                if ray.enter(&expanded).is_none_or(|(t, _)| t > 1.) {
                    continue;
                }
                if stats.neighbors >= 1024 {
                    return false;
                }
                stats.neighbors += 1;
                // Partial supports, gates and wet cells keep their original four-way path.
                if self.view.collision_boxes(cell - IVec3::Y) != [Aabb::FULL] {
                    return false;
                }
                for dy in 0..self.kind.size().y.ceil() as i32 {
                    let Some(id) = self.view.block(cell + IVec3::Y * dy) else {
                        return false;
                    };
                    let state = registry.state(id);
                    if !state.collision.is_empty() || state.fluid.is_some() {
                        return false;
                    }
                }
            }
        }
        true
    }

    /// Simulate precisely the short arc the mover will use before approving a dry ledge.
    fn jump(&self, mut feet: Vec3, target: Vec3) -> bool {
        let mut vertical = PlayerMotion::JUMP_SPEED;
        for _ in 0..18 {
            let (step, speed) =
                self.stride(feet, (target - feet).with_y(0.), vertical, false);
            feet += step.delta;
            if !Animal::fits_world(self.kind, feet) {
                return false;
            }
            if step.blocked.y {
                return vertical <= 0.
                    && (feet.y - target.y).abs() <= 0.01
                    && self.water(feet) == Water::Dry
                    && VoxelCollider::new(&self.view)
                        .sweep(
                            Animal::bounds_at(self.kind, feet),
                            Vec3::NEG_Y * 0.02,
                        )
                        .blocked
                        .y;
            }
            vertical = speed;
        }
        false
    }

    /// Test a four-connected edge. A jump with no budget is explicitly deferred, never dropped.
    fn edge(
        &self,
        from: Vec3,
        water: Water,
        next: Node,
        verified_origin: bool,
        stats: &mut WildlifeStats,
    ) -> Edge {
        let delta = next.feet() - from;
        let body = Animal::bounds_at(self.kind, from);
        let collider = VoxelCollider::new(&self.view);
        if water == Water::Swim {
            let rise = delta.y.max(0.);
            let movement = collider.sweep(body, delta.with_y(rise));
            return if (movement.delta - delta.with_y(rise)).length_squared()
                < 1e-5
            {
                Edge::Pass(18)
            } else {
                Edge::Blocked
            };
        }
        if delta.y > PlayerMotion::STEP_HEIGHT + 0.001 {
            // A removed bridge cannot become a launch surface between search slices.
            if next.water != Water::Dry
                || water != Water::Dry
                || !collider.sweep(body, Vec3::NEG_Y * 0.015).blocked.y
            {
                return Edge::Blocked;
            }
            if stats.jumps >= 8 {
                return Edge::Pause;
            }
            stats.jumps += 1;
            let takeoff = self.takeoff(from, next.feet());
            let approach = takeoff - from;
            let launch = Animal::bounds_at(self.kind, takeoff);
            // The approach must be unobstructed and end on real, dry support.
            return if (collider.sweep(body, approach).delta - approach)
                .length_squared()
                < 1e-6
                && collider.sweep(launch, Vec3::NEG_Y * 0.015).blocked.y
                && self.water(takeoff) == Water::Dry
                && self.jump(takeoff, next.feet())
            {
                Edge::Pass(30)
            } else {
                Edge::Blocked
            };
        }
        // Both non-start nodes already have verified support and revision stamps.
        // A clear level sweep needs no second ground probe. A clipped edge still
        // goes through the real step solver for partial and connected shapes.
        if verified_origin
            && water == Water::Dry
            && next.water == Water::Dry
            && delta.y.abs() < f32::EPSILON
            && !collider.sweep(body, delta).blocked.any()
        {
            return Edge::Pass(10);
        }
        let across = collider.sweep_with_step(
            body,
            delta.with_y(-0.02),
            PlayerMotion::STEP_HEIGHT,
        );
        if (across.delta - delta).xz().length_squared() > 1e-5 {
            return Edge::Blocked;
        }
        let down =
            collider.sweep(body.translated(across.delta), Vec3::NEG_Y * 1.01);
        if !down.blocked.y
            || (across.delta.y + down.delta.y - delta.y).abs() > 0.003
        {
            return Edge::Blocked;
        }
        let step = if delta.y.abs() > 0.01 { 4 } else { 0 };
        let wade = if next.water == Water::Wade { 8 } else { 0 };
        Edge::Pass(10 + step + wade)
    }
}

enum Edge {
    Blocked,
    Pause,
    Pass(u32),
}

/// Only the best predecessor for each cell is retained, bounded separately from expansions.
struct Link {
    cost: u32,
    parent: Node,
    closed: bool,
}

#[derive(TypedBuilder)]
struct Search {
    origin: Vec3,
    start: Node,
    target: Goal,
    links: HashMap<Node, Link>,
    open: BinaryHeap<Reverse<(u32, u32, Node)>>,
    #[builder(default)]
    paused: Option<(Node, usize)>,
    #[builder(default)]
    closed: usize,
    #[builder(default)]
    stamps: Footprint,
}

enum Progress {
    Pending,
    Found(Node),
    Failed,
}

impl Search {
    /// Make a local search; a distant target is approached over multiple short plans.
    fn start(origin: Vec3, target: Goal, water: Water) -> Self {
        let start = Node::at(origin, water);
        let h = start.estimate(target);
        Self::builder()
            .origin(origin)
            .start(start)
            .target(target)
            .links(HashMap::from([(
                start,
                Link {
                    cost: 0,
                    parent: start,
                    closed: false,
                },
            )]))
            .open(BinaryHeap::from([Reverse((h, h, start))]))
            .build()
    }

    /// Consume one time slice in stable cost, heuristic and coordinate order.
    fn advance(
        &mut self,
        terrain: &AnimalTerrain<'_, '_>,
        travel: &Travel<'_, '_>,
        stats: &mut WildlifeStats,
    ) -> Progress {
        let limit = (stats.expansions + 32).min(256);
        if !self.stamps.current(terrain) {
            return Progress::Failed;
        }
        while stats.expansions < limit {
            let (node, first) = if let Some(pending) = self.paused.take() {
                pending
            } else {
                if self.closed >= 128 {
                    return Progress::Failed;
                }
                let Some(Reverse((cost, h, node))) = self.open.pop() else {
                    return Progress::Failed;
                };
                let Some(link) = self.links.get_mut(&node) else {
                    continue;
                };
                if link.closed || link.cost + h != cost {
                    continue;
                }
                link.closed = true;
                stats.expansions += 1;
                self.closed += 1;
                let offset = (node.feet() - self.origin).abs();
                let reached = match self.target {
                    Goal::Shore => node.water != Water::Swim,
                    Goal::Land(goal) => {
                        (h == 0 && (node.feet().y - goal.y).abs() < 1.1)
                            || (offset.xz().max_element() >= 11.5
                                && h < self.start.estimate(self.target))
                    },
                };
                if reached {
                    return Progress::Found(node);
                }
                (node, 0)
            };
            let Some(link) = self.links.get(&node) else {
                return Progress::Failed;
            };
            let cost = link.cost;
            let from = if node == self.start {
                self.origin
            } else {
                node.feet()
            };
            for (index, dir) in DIRECTIONS.into_iter().enumerate().skip(first) {
                if stats.neighbors >= 1024 {
                    self.paused = Some((node, index));
                    return Progress::Pending;
                }
                stats.neighbors += 1;
                let to =
                    node.feet() + Vec3::new(dir.x as f32, 0., dir.y as f32);
                if (to - self.start.feet()).xz().abs().max_element() > 12.
                    || !self.stamps.include(terrain, from, to)
                {
                    continue;
                }
                let Some(next) =
                    travel.support(from, to, self.target == Goal::Shore)
                else {
                    continue;
                };
                if (next.feet().y - self.origin.y).abs() > 4.001
                    || self.links.get(&next).is_some_and(|link| {
                        link.closed || link.cost <= cost + 10
                    })
                {
                    continue;
                }
                let step = match travel.edge(
                    from,
                    node.water,
                    next,
                    node != self.start,
                    stats,
                ) {
                    Edge::Pause => {
                        self.paused = Some((node, index));
                        return Progress::Pending;
                    },
                    Edge::Blocked => continue,
                    Edge::Pass(step) => step,
                };
                let total = cost + step;
                if self.links.get(&next).is_some_and(|link| total >= link.cost)
                {
                    continue;
                }
                if self.links.len() == 256 && !self.links.contains_key(&next) {
                    return Progress::Failed;
                }
                self.links.insert(
                    next,
                    Link {
                        cost: total,
                        parent: node,
                        closed: false,
                    },
                );
                let h = next.estimate(self.target);
                self.open.push(Reverse((total + h, h, next)));
            }
        }
        Progress::Pending
    }

    /// Retain only the forward segment and its revision witnesses, never the frontier.
    fn finish(
        mut self,
        mut end: Node,
        terrain: &AnimalTerrain<'_, '_>,
        travel: &Travel<'_, '_>,
        stats: &mut WildlifeStats,
        following: bool,
    ) -> Route {
        let mut points = VecDeque::new();
        // Keep four-way expansion, but do not force a walking leader's follower through
        // every cell center when the complete straight corridor is dry and supported.
        if following
            && end != self.start
            && self.start.water == Water::Dry
            && end.water == Water::Dry
            && self.stamps.include(terrain, self.origin, end.feet())
            && travel.corridor(terrain, self.origin, end.feet(), stats)
        {
            points.push_back(end.feet());
            return Route {
                points,
                stamps: self.stamps,
                direct: true,
            };
        }
        while end != self.start {
            points.push_front(end.feet());
            if points.len() > 16 {
                points.pop_back();
            }
            let Some(link) = self.links.get(&end) else {
                break;
            };
            end = link.parent;
        }
        Route {
            points,
            stamps: self.stamps,
            direct: false,
        }
    }
}

struct Route {
    points: VecDeque<Vec3>,
    stamps: Footprint,
    direct: bool,
}

/// One pending request per animal, at most eight of them owning a live search.
#[derive(TypedBuilder)]
pub(super) struct Navigation {
    #[builder(default)]
    pub(super) goal: Option<Goal>,
    #[builder(default, setter(skip))]
    route: Option<Route>,
    #[builder(default, setter(skip))]
    search: Option<Box<Search>>,
    #[builder(default)]
    pub(super) retry: u64,
    #[builder(default)]
    queued: u64,
    #[builder(default)]
    planned: u64,
    #[builder(default)]
    pub(super) failed_since: Option<u64>,
}

impl Default for Navigation {
    /// Reset goals and failed-route deadlines with the same defaults as a new search.
    fn default() -> Self {
        Self::builder().build()
    }
}

impl Navigation {
    /// Discard all navigation work when intent, lifetime or terrain changes.
    pub(super) fn stop(&mut self) {
        *self = Self::default();
    }

    /// Do not rebuild a usable follow route for every small change of the leader's feet.
    pub(super) fn seek(&mut self, goal: Goal, tick: u64) {
        if self.goal.is_some_and(|old| match (old, goal) {
            (Goal::Land(a), Goal::Land(b)) => {
                a.distance_squared(b) <= 4. || tick < self.planned + 6
            },
            _ => old == goal,
        }) {
            return;
        }
        self.goal = Some(goal);
        self.route = None;
        self.search = None;
        self.queued = tick;
    }

    /// Validate the full result before each step, consuming only physically reached points.
    pub(super) fn waypoint(
        &mut self,
        terrain: &AnimalTerrain<'_, '_>,
        feet: Vec3,
        tick: u64,
    ) -> Option<(Vec3, bool)> {
        let route = self.route.as_mut()?;
        if !route.stamps.current(terrain) {
            self.route = None;
            self.queued = tick;
            return None;
        }
        while route.points.front().is_some_and(|p| {
            p.xz().distance_squared(feet.xz()) <= 0.0004
                && (p.y - feet.y).abs() < 0.07
        }) {
            route.points.pop_front();
        }
        if let Some(&point) = route.points.front() {
            return Some((point, route.direct));
        }
        self.stop();
        None
    }

    /// Apply deterministic backoff rather than repeatedly searching a sealed enclosure.
    pub(super) fn fail(&mut self, tick: u64, delay: u64) {
        self.route = None;
        self.search = None;
        self.retry = tick + delay;
        self.failed_since.get_or_insert(tick);
    }
}

impl Animals {
    /// Resume existing searches first, reserving the final free slice for the oldest request.
    pub(super) fn navigate(
        &mut self,
        terrain: &AnimalTerrain<'_, '_>,
        tick: u64,
    ) {
        let mut queue: Vec<_> = self
            .active
            .iter()
            .filter_map(|(&key, animal)| {
                let nav = &animal.nav;
                let goal = nav.goal?;
                if nav.route.is_some() || tick < nav.retry {
                    return None;
                }
                let priority = match animal.action {
                    AnimalAction::Recover => 0,
                    _ if animal.following().is_some() => 1,
                    AnimalAction::Flee => 2,
                    _ => 3,
                };
                Some((nav.search.is_none(), priority, nav.queued, key, goal))
            })
            .collect();
        self.stats.waiting = queue.len();
        queue.sort_by_key(|&(new, priority, queued, key, _)| {
            (new, priority, queued, key)
        });
        if queue.len() > 8
            && queue.iter().take(8).any(|entry| entry.0)
            && let Some((oldest, _)) = queue
                .iter()
                .enumerate()
                .skip(7)
                .min_by_key(|(_, entry)| (entry.2, entry.3))
        {
            queue.swap(7, oldest);
        }
        for (_, _, _, key, goal) in queue.into_iter().take(8) {
            let Some(animal) = self.active.get_mut(&key) else {
                continue;
            };
            let origin = animal.position();
            let travel = Travel {
                view: terrain.reader.view(),
                kind: animal.kind(),
                speed: animal.speed(),
            };
            let following = animal.following().is_some();
            let nav = &mut animal.nav;
            let search = nav.search.get_or_insert_with(|| {
                nav.planned = tick;
                // No displacement separates sensing from the launch of this search.
                let water =
                    animal.water.unwrap_or_else(|| travel.water(origin));
                Box::new(Search::start(origin, goal, water))
            });
            match search.advance(terrain, &travel, &mut self.stats) {
                Progress::Pending => self.stats.searches += 1,
                Progress::Failed => nav
                    .fail(tick, 15 + key.sample(&terrain.generator, tick) % 31),
                Progress::Found(end) => {
                    // Only actual forward motion clears a failure interval.
                    nav.route = nav.search.take().map(|search| {
                        search.finish(
                            end,
                            terrain,
                            &travel,
                            &mut self.stats,
                            following,
                        )
                    });
                },
            }
        }
    }
}
