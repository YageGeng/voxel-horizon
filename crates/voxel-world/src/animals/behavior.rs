//! Staggered sensing and deterministic grazing, rest and threat responses.

use super::*;
use crate::ReadVoxels;
use navigation::{Goal, Travel, Water};
use voxel_block::BlockId;
use voxel_chunk::Biome;
use voxel_physics::{Ray, SolidQuery};

/// A grazing site is an observed block, not an item pickup or an edit.
#[derive(Clone, Copy)]
struct Forage {
    cell: IVec3,
    state: BlockId,
    stand: Vec3,
}

/// A leader is a revocable connection reference, never a persistent owner.
#[derive(Clone, Copy, TypedBuilder)]
struct Lead {
    id: u64,
    origin: Vec3,
    seen: Vec3,
    last_seen: u64,
    #[builder(default)]
    stopped: bool,
}

/// Short-lived decisions are deliberately absent from the disk record.
#[derive(TypedBuilder)]
pub(super) struct Brain {
    #[builder(default)]
    next_sense: u64,
    #[builder(default)]
    counter: u64,
    #[builder(default)]
    until: u64,
    #[builder(default)]
    safe_since: Option<u64>,
    #[builder(default, setter(skip))]
    forage: Option<Forage>,
    #[builder(default)]
    pub(super) stalled: u8,
    #[builder(default, setter(skip))]
    lead: Option<Lead>,
    #[builder(default)]
    calm: Option<(u64, u64)>,
    #[builder(default)]
    reconsider: u64,
}

impl Default for Brain {
    /// Wake through the same builder defaults as a newly born animal.
    fn default() -> Self {
        Self::builder().build()
    }
}

impl AnimalVisitor {
    /// Qualified food only attracts the species that can actually eat this item.
    fn attracts(self, kind: AnimalKind, foods: &AnimalFoods) -> bool {
        self.hand.is_some_and(|item| foods.accepts(kind, item))
    }
}

impl AnimalTerrain<'_, '_> {
    /// A person hidden by solid terrain cannot frighten an animal through a wall.
    fn sees(&self, animal: &Animal, visitor: AnimalVisitor) -> bool {
        let origin = animal.position() + Vec3::Y * animal.kind().size().y * 0.7;
        let dir = visitor.position + Vec3::Y * 1.35 - origin;
        let view = self.reader.view();
        Ray { origin, dir }
            .cast_boxes(dir.length(), |cell| view.collision_boxes(cell))
            .is_none()
    }

    /// Observe the visible plant or water and a neighboring stand without modifying either.
    fn forage(&self, animal: &Animal, offset: IVec2) -> Option<Forage> {
        let view = self.reader.view();
        let origin = animal.position().floor().as_ivec3();
        let mut cell = origin + IVec3::new(offset.x, 0, offset.y);
        let kind = animal.kind();
        let registry = self.reader.registry();
        for y in [0, 1, -1, -2] {
            cell.y = origin.y + y;
            let id = view.overlay(cell).or_else(|| view.block(cell))?;
            if id == BlockId::AIR {
                continue;
            }
            let block = registry.block_of(id);
            let natural = match kind {
                AnimalKind::Sailbuck => {
                    matches!(
                        registry.property(id, "source_sprite"),
                        Some(
                            "ShortGrass" | "SavannaGrass" | "TallSavannaGrass"
                        )
                    ) || block.name.path() == "short_grass"
                },
                AnimalKind::Hazelcurl => {
                    matches!(
                        registry.property(id, "source_sprite"),
                        Some("WildFlax" | "LingonBerry" | "Blueberry")
                    ) || (block.name == self.generator.config().blocks.grass
                        && matches!(
                            self.map.0.biome(cell.x, cell.z),
                            Some(Biome::Forest | Biome::MixedForest)
                        ))
                },
                AnimalKind::Reedheron => {
                    registry
                        .state(id)
                        .fluid
                        .is_some_and(|level| !level.is_falling())
                        || block.name.path() == "reed"
                        || registry.property(id, "source_sprite")
                            == Some("Reed")
                },
            };
            if !natural {
                continue;
            }
            let side = if offset.x.abs() >= offset.y.abs() {
                IVec3::X * offset.x.signum()
            } else {
                IVec3::Z * offset.y.signum()
            };
            let stand = (cell - side).as_vec3() + Vec3::new(0.5, 0., 0.5);
            return Some(Forage {
                cell,
                state: id,
                stand,
            });
        }
        None
    }
}

impl Animal {
    /// Set a transition tick once so repeated network samples do not restart animation.
    pub(super) fn transition(&mut self, action: AnimalAction, tick: u64) {
        if self.action != action {
            self.action = action;
            self.started = tick;
        }
    }

    /// Replication can prioritize the current follower without revealing the leader on the wire.
    pub fn following(&self) -> Option<u64> {
        self.brain.lead.map(|lead| lead.id)
    }

    /// Commit an already validated feeding in the same call that removed one main-hand item.
    pub fn fed(&mut self, visitor: u64, tick: u64) {
        self.nav.stop();
        self.brain.forage = None;
        self.brain.calm = Some((visitor, tick + AnimalAction::EAT_TICKS + 600));
        self.record.feed_cooldown = AnimalAction::FEED_COOLDOWN;
        self.record.retained = true;
        self.record.roam_center = self.record.last_safe;
        self.transition(AnimalAction::Eat, tick);
    }

    /// Release transient trust and leadership before a connection ID can be reused.
    pub fn forget(&mut self, id: u64, tick: u64) {
        if self.brain.calm.is_some_and(|(player, _)| player == id) {
            self.brain.calm = None;
        }
        if self.following() == Some(id) {
            self.release(tick);
        }
    }

    /// Finish a lead at the latest safe stand even when the food was consumed or switched away.
    fn release(&mut self, tick: u64) {
        self.brain.lead = None;
        self.record.roam_center = self.record.last_safe;
        self.nav.stop();
        if matches!(self.action, AnimalAction::Follow | AnimalAction::Wade) {
            self.transition(AnimalAction::Idle, tick);
            self.brain.until = tick + 45;
        }
    }

    /// A valid food display or the last feeder's temporary calm suppresses only that threat.
    fn alarmed_by(
        &self,
        v: AnimalVisitor,
        terrain: &AnimalTerrain<'_, '_>,
        tick: u64,
    ) -> bool {
        !v.attracts(self.kind(), &terrain.foods)
            && !self
                .brain
                .calm
                .is_some_and(|(id, until)| id == v.id && tick < until)
    }

    /// Commit retention together with the successful transfer. A disconnect or save can
    /// otherwise release the leader before another fixed tick sees the new habitat cell.
    pub(super) fn relocate(&mut self, census: &mut Census, feet: Vec3) -> bool {
        // Use the same birth identity for spatial transfers and external lifetime tracking.
        // A separation can otherwise push a valid animal above an edited ceiling.
        if !Self::fits_world(self.kind(), feet)
            || !census.transfer(self.key(), self.position(), feet)
        {
            return false;
        }
        self.face(feet);
        self.water = None;
        self.record.position = feet;
        if let Some(lead) = self.brain.lead
            && (feet.xz().distance_squared(lead.origin.xz()) >= 64.
                || Census::cell(feet) != Census::cell(lead.origin))
        {
            self.record.retained = true;
        }
        true
    }

    /// Check the hand every tick, but only update a hidden target from its last visible pose.
    fn follow(
        &mut self,
        terrain: &AnimalTerrain<'_, '_>,
        visitors: &[AnimalVisitor],
        tick: u64,
    ) {
        let Some(mut lead) = self.brain.lead else {
            return;
        };
        let feet = self.position();
        let Some(visitor) = visitors.iter().find(|v| {
            v.id == lead.id
                && v.attracts(self.kind(), &terrain.foods)
                && v.position.distance_squared(feet) <= 169.
        }) else {
            self.release(tick);
            return;
        };
        if self.action == AnimalAction::Eat {
            return;
        }
        if self.action == AnimalAction::Recover
            || visitors.iter().any(|v| {
                v.id != lead.id
                    && v.position.distance_squared(feet) < 4.
                    && self.alarmed_by(*v, terrain, tick)
                    && terrain.sees(self, *v)
            })
        {
            self.release(tick);
            self.brain.next_sense = tick;
            return;
        }
        if terrain.sees(self, *visitor) {
            lead.seen = visitor.position;
            lead.last_seen = tick;
        }
        if tick >= lead.last_seen + 45
            || self
                .nav
                .failed_since
                .is_some_and(|since| tick >= since + 90)
        {
            self.release(tick);
            self.brain.reconsider = tick + 45;
            return;
        }
        self.pursue(lead, tick);
    }

    /// Start or continue a confirmed lead without ray-testing the same holder twice.
    fn pursue(&mut self, mut lead: Lead, tick: u64) {
        let feet = self.position();
        // A wading follower keeps both its leader and the existing shallow-water phase.
        if self.action != AnimalAction::Wade {
            self.transition(AnimalAction::Follow, tick);
        }
        let distance = feet.distance(lead.seen);
        lead.stopped = if lead.stopped {
            distance <= 2.5
        } else {
            distance <= 1.8
        };
        if lead.stopped {
            self.nav.stop();
            self.face(lead.seen);
        } else {
            self.nav.seek(Goal::Land(lead.seen), tick);
        }
        self.brain.lead = Some(lead);
    }

    /// Keep deterministic choices per birth key, independent of visits to unrelated terrain.
    fn random(&mut self, terrain: &AnimalTerrain<'_, '_>) -> u64 {
        self.brain.counter = self.brain.counter.wrapping_add(1);
        self.record
            .key()
            .sample(&terrain.generator, self.brain.counter)
    }

    /// Stop before picking another local destination to avoid constant pacing.
    pub(super) fn rest(&mut self, terrain: &AnimalTerrain<'_, '_>, tick: u64) {
        self.transition(AnimalAction::Idle, tick);
        self.brain.until = tick + 45 + self.random(terrain) % 76;
        self.brain.forage = None;
        self.nav.stop();
    }

    /// Match each species' gait in blocks per second. Falling uses an independent velocity.
    pub(super) fn speed(&self) -> f32 {
        match (self.action, self.kind()) {
            (AnimalAction::Follow | AnimalAction::Wade, kind)
                if self.brain.lead.is_some() =>
            {
                let near = match kind {
                    AnimalKind::Sailbuck => 3.6,
                    AnimalKind::Hazelcurl => 3.3,
                    AnimalKind::Reedheron => 3.1,
                };
                let distance = self
                    .brain
                    .lead
                    .map_or(0., |lead| self.position().distance(lead.seen));
                near + (4.8 - near) * ((distance - 4.) / 4.).clamp(0., 1.)
            },
            (AnimalAction::Recover, _) => 1.8,
            (AnimalAction::Flee, AnimalKind::Sailbuck) => 4.8,
            (AnimalAction::Flee, AnimalKind::Hazelcurl) => 4.2,
            (AnimalAction::Flee, AnimalKind::Reedheron) => 3.9,
            (_, AnimalKind::Sailbuck) => 1.2,
            (_, AnimalKind::Hazelcurl) => 0.9,
            (_, AnimalKind::Reedheron) => 0.8,
        }
    }

    /// Choose a reachable grazing face first, then a small stroll or a return to the home range.
    fn wander(&mut self, terrain: &AnimalTerrain<'_, '_>, tick: u64) {
        let feet = self.position();
        let home = self.record.roam_center;
        let mut goal = home;
        if feet.xz().distance_squared(home.xz()) <= 16. * 16. {
            for i in 0..6 {
                let bits = self.random(terrain);
                let angle = (bits % 6283) as f32 / 1000.;
                let radius = 1. + i as f32 * 0.88;
                let offset =
                    (Vec2::from_angle(angle) * radius).round().as_ivec2();
                if let Some(site) = terrain.forage(self, offset) {
                    self.brain.forage = Some(site);
                    goal = site.stand;
                    break;
                }
            }
            if self.brain.forage.is_none() {
                let bits = self.random(terrain);
                let offset = Vec2::from_angle((bits % 6283) as f32 / 1000.)
                    * (2. + ((bits >> 16) % 4) as f32);
                goal = feet + Vec3::new(offset.x, 0., offset.y);
            }
        }
        self.nav.seek(Goal::Land(goal), tick);
        self.transition(AnimalAction::Walk, tick);
    }

    /// Retire grazing if the plant is harvested; never consume an item or mutate a block.
    fn idle(&mut self, terrain: &AnimalTerrain<'_, '_>, tick: u64) {
        // A heron can display Wade while stopped at its leader's hand.
        if self.brain.lead.is_some() {
            return;
        }
        if let Some(site) = self.brain.forage {
            let view = terrain.reader.view();
            if view.overlay(site.cell).or_else(|| view.block(site.cell))
                != Some(site.state)
            {
                self.rest(terrain, tick);
                return;
            }
            if self.action != AnimalAction::Forage
                && self.position().xz().distance_squared(site.stand.xz()) < 0.12
                && (self.position().y - site.stand.y).abs() < 1.2
            {
                self.nav.stop();
                self.face(site.cell.as_vec3() + 0.5);
                self.transition(AnimalAction::Forage, tick);
                self.brain.until = tick + 45 + self.random(terrain) % 46;
            }
        }
        match self.action {
            AnimalAction::Idle if tick >= self.brain.until => {
                self.wander(terrain, tick)
            },
            AnimalAction::Forage if tick >= self.brain.until => {
                self.rest(terrain, tick)
            },
            AnimalAction::Walk | AnimalAction::Wade
                if self.nav.goal.is_none()
                    || self.nav.failed_since.is_some() =>
            {
                self.rest(terrain, tick)
            },
            _ => {},
        }
    }

    /// Flee the nearest threat selected during this tick's shared visibility pass.
    fn sense(
        &mut self,
        terrain: &AnimalTerrain<'_, '_>,
        threat: Option<AnimalVisitor>,
        tick: u64,
    ) {
        if self.brain.lead.is_some()
            || matches!(self.action, AnimalAction::Recover | AnimalAction::Eat)
        {
            return;
        }
        let fleeing = self.action == AnimalAction::Flee;
        if let Some(visitor) = threat {
            self.brain.safe_since = None;
            if !fleeing {
                self.brain.forage = None;
                self.nav.stop();
                self.transition(AnimalAction::Flee, tick);
            }
            let away = (self.position() - visitor.position)
                .with_y(0.)
                .normalize_or(Vec3::X);
            let same_direction = matches!(
                self.nav.goal,
                Some(Goal::Land(goal)) if (goal - self.position()).dot(away) > 0.
            );
            if !same_direction
                || self.nav.failed_since.is_some() && tick >= self.nav.retry
            {
                // Small alternating turns give a blocked animal a different opening to try.
                let bits = self.random(terrain);
                let turn = if self.nav.failed_since.is_some() {
                    ((bits % 201) as f32 - 100.) * 0.012
                } else {
                    0.
                };
                let goal = self.position()
                    + Quat::from_rotation_y(turn)
                        * away
                        * (5. + (bits % 5) as f32);
                self.nav.seek(Goal::Land(goal), tick);
                self.face(goal);
            }
        } else if fleeing
            && tick >= *self.brain.safe_since.get_or_insert(tick) + 30
        {
            self.brain.safe_since = None;
            self.rest(terrain, tick);
        }
    }

    /// Recovery preempts every activity, including a short feeding animation.
    fn check_water(&mut self, terrain: &AnimalTerrain<'_, '_>, tick: u64) {
        let travel = Travel {
            view: terrain.reader.view(),
            kind: self.kind(),
            speed: self.speed(),
        };
        let water = travel.water(self.position());
        self.water = Some(water);
        if water == Water::Swim {
            if self.action != AnimalAction::Recover {
                self.nav.stop();
                self.brain.forage = None;
                self.transition(AnimalAction::Recover, tick);
            }
            self.nav.seek(Goal::Shore, tick);
        } else if self.action == AnimalAction::Recover {
            self.rest(terrain, tick);
        }
    }
}

/// Reuse one small ordered visitor buffer for the entire perception slice. Only the
/// nearest visible threat and globally competing offers survive each animal's scan.
#[derive(Default)]
struct Sightings {
    nearby: Vec<(f32, AnimalVisitor)>,
    offers: Vec<(f32, u64, AnimalKey, Vec3)>,
}

impl Sightings {
    /// Rank up to sixteen people once. A non-holder can only be a threat and a holder
    /// can only be an offer, so the two decisions share one visibility test per visitor.
    fn scan(
        &mut self,
        animal: &Animal,
        terrain: &AnimalTerrain<'_, '_>,
        visitors: &[AnimalVisitor],
        tick: u64,
    ) -> Option<AnimalVisitor> {
        if animal.brain.lead.is_some()
            || matches!(
                animal.action,
                AnimalAction::Recover | AnimalAction::Eat
            )
        {
            return None;
        }
        let mut radius: f32 = match animal.kind() {
            AnimalKind::Sailbuck => 6.,
            AnimalKind::Hazelcurl => 5.,
            AnimalKind::Reedheron => 7.,
        };
        if animal.action == AnimalAction::Flee {
            radius += 3.;
        }
        self.nearby.clear();
        for &visitor in visitors {
            let distance = visitor.position.distance_squared(animal.position());
            if distance > radius.max(9.).powi(2) {
                continue;
            }
            let index = self.nearby.partition_point(|(d, other)| {
                d.total_cmp(&distance)
                    .then(other.id.cmp(&visitor.id))
                    .is_lt()
            });
            if index < 16 {
                self.nearby.truncate(15);
                self.nearby.insert(index, (distance, visitor));
            }
        }
        let start = self.offers.len();
        let mut threat = None;
        for &(distance, visitor) in &self.nearby {
            if visitor.attracts(animal.kind(), &terrain.foods) {
                if tick >= animal.brain.reconsider
                    && distance <= 81.
                    && terrain.sees(animal, visitor)
                {
                    // Arbitrate on the same stable identity used by the spatial index.
                    self.offers.push((
                        distance,
                        visitor.id,
                        animal.key(),
                        visitor.position,
                    ));
                }
            } else if threat.is_none()
                && distance <= radius * radius
                && animal.alarmed_by(visitor, terrain, tick)
                && terrain.sees(animal, visitor)
            {
                threat = Some(visitor);
                if distance < 4. {
                    // A close threat preempts even a nearer offer from this same slice.
                    self.offers.truncate(start);
                    break;
                }
            }
        }
        threat
    }

    /// Keep existing pairs and arbitrate new ones by distance, connection ID, then birth key.
    fn assign(mut self, animals: &mut Animals, tick: u64) {
        if self.offers.is_empty() {
            return;
        }
        let mut followers = HashMap::<u64, usize>::new();
        for id in animals.active.values().filter_map(Animal::following) {
            *followers.entry(id).or_default() += 1;
        }
        self.offers.sort_unstable_by(|a, b| {
            a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2))
        });
        for (_, id, key, position) in self.offers {
            let count = followers.entry(id).or_default();
            let Some(animal) = animals.active.get_mut(&key) else {
                continue;
            };
            if *count == 3 || animal.brain.lead.is_some() {
                continue;
            }
            animal.brain.forage = None;
            animal.nav.stop();
            let lead = Lead::builder()
                .id(id)
                .origin(animal.position())
                .seen(position)
                .last_seen(tick)
                .build();
            animal.pursue(lead, tick);
            *count += 1;
        }
    }
}

impl Animals {
    /// Serve overdue perceptions first so even a full population fits the six-tick cadence.
    pub(super) fn decide(
        &mut self,
        terrain: &AnimalTerrain<'_, '_>,
        visitors: &[AnimalVisitor],
        tick: u64,
    ) {
        let mut due = Vec::new();
        for (&key, animal) in &mut self.active {
            if animal.brain.next_sense == 0 {
                animal.brain.next_sense =
                    tick + key.sample(&terrain.generator, 1) % 6;
                animal.rest(terrain, tick);
            }
            animal.check_water(terrain, tick);
            if animal.action == AnimalAction::Eat
                && tick >= animal.started + AnimalAction::EAT_TICKS
            {
                animal.rest(terrain, tick);
            }
            animal.follow(terrain, visitors, tick);
            if tick >= animal.brain.next_sense {
                due.push((animal.brain.next_sense, key, None));
            }
        }
        due.sort_unstable_by_key(|&(when, key, _)| (when, key));
        due.truncate(24);
        let mut sightings = Sightings::default();
        for (_, key, threat) in &mut due {
            if let Some(animal) = self.active.get(key) {
                *threat = sightings.scan(animal, terrain, visitors, tick);
            }
        }
        sightings.assign(self, tick);
        for (_, key, threat) in due {
            let Some(animal) = self.active.get_mut(&key) else {
                continue;
            };
            animal.sense(terrain, threat, tick);
            animal.brain.next_sense = tick + 6;
            self.stats.perceptions += 1;
        }
        for animal in self.active.values_mut() {
            animal.idle(terrain, tick);
        }
    }
}
