//! Sparse current-position buckets and a bounded cache for unmodified wildlife.

use super::*;
use crate::{ChunkRevision, ReadVoxels};
use habitat::nearest;
use std::{collections::BTreeSet, sync::LazyLock};
use voxel_physics::{Sweep, VoxelCollider};

/// Each cell owns at most four lookup keys, including long-term dormant lives.
#[derive(Default)]
pub(super) struct Census {
    cells: HashMap<[i32; 2], Vec<AnimalKey>>,
    regions: HashMap<[i32; 2], usize>,
}

impl Census {
    /// Use floor and Euclidean division so the negative side of zero has its own cell.
    pub(super) fn cell(position: Vec3) -> [i32; 2] {
        position
            .floor()
            .as_ivec3()
            .xz()
            .div_euclid(IVec2::splat(64))
            .to_array()
    }

    /// Verify each saved position still owns the cell slot admitted under both quotas.
    pub(super) fn contains(&self, record: &AnimalRecord) -> bool {
        self.cells
            .get(&Self::cell(record.position))
            .is_some_and(|keys| keys.contains(&record.key()))
    }

    /// Reserve both quotas before publishing a new identity.
    pub(super) fn admit(&mut self, key: AnimalKey, position: Vec3) -> bool {
        let cell = Self::cell(position);
        let region = cell.map(|n| n.div_euclid(8));
        if self.cells.get(&cell).is_some_and(|keys| keys.len() >= 4)
            || self.regions.get(&region).copied().unwrap_or(0) >= 96
        {
            return false;
        }
        self.cells.entry(cell).or_default().push(key);
        *self.regions.entry(region).or_default() += 1;
        true
    }

    /// Free empty buckets so long travel cannot grow the spatial index by itself.
    fn release(&mut self, key: AnimalKey, cell: [i32; 2]) {
        if let Some(keys) = self.cells.get_mut(&cell) {
            keys.retain(|k| *k != key);
            if keys.is_empty() {
                self.cells.remove(&cell);
            }
        }
        let region = cell.map(|n| n.div_euclid(8));
        if let Some(count) = self.regions.get_mut(&region) {
            *count -= 1;
            if *count == 0 {
                self.regions.remove(&region);
            }
        }
    }

    /// A move inside a full region must transfer its existing slot, never reserve two.
    pub(super) fn transfer(
        &mut self,
        key: AnimalKey,
        old: Vec3,
        next: Vec3,
    ) -> bool {
        let from = Self::cell(old);
        let to = Self::cell(next);
        if from == to {
            return true;
        }
        let region = to.map(|n| n.div_euclid(8));
        if self.cells.get(&to).is_some_and(|keys| keys.len() >= 4)
            || (from.map(|n| n.div_euclid(8)) != region
                && self.regions.get(&region).copied().unwrap_or(0) >= 96)
        {
            return false;
        }
        self.release(key, from);
        self.admit(key, next)
    }
}

/// Search the old location, its last safe fallback, then stable nearby supported positions.
static RECOVERY: LazyLock<Vec<IVec3>> = LazyLock::new(|| {
    let mut offsets: Vec<_> = (-4..=4)
        .flat_map(|x| {
            (-4..=4)
                .flat_map(move |z| (-2..=2).map(move |y| IVec3::new(x, y, z)))
        })
        .filter(|offset| offset.xz().length_squared() <= 16)
        .collect();
    offsets.sort_by_key(|p| (p.length_squared(), p.to_array()));
    offsets
});

/// Blocked records only retry a completed search after installation or edits change its inputs.
#[derive(Default)]
pub(super) struct Relocation {
    next: usize,
    terrain: Vec<(ChunkPos, Entity, ChunkRevision)>,
}

impl Relocation {
    /// Revalidate the full local search window, including a same-revision chunk replacement.
    fn resume(
        &mut self,
        terrain: &AnimalTerrain<'_, '_>,
        position: Vec3,
    ) -> bool {
        let cell = position.floor().as_ivec3();
        let lo = ChunkPos::from_world(cell - IVec3::splat(5)).0.0;
        let hi = ChunkPos::from_world(cell + IVec3::splat(5)).0.0;
        let mut stamps = Vec::new();
        for x in lo.x..=hi.x {
            for y in lo.y..=hi.y {
                for z in lo.z..=hi.z {
                    let pos = ChunkPos(IVec3::new(x, y, z));
                    if let Some(&entity) = terrain.map.0.get(&pos)
                        && let Ok(&revision) = terrain.revisions.get(entity)
                    {
                        stamps.push((pos, entity, revision));
                    }
                }
            }
        }
        if self.terrain != stamps {
            self.terrain = stamps;
            self.next = 0;
        }
        self.next < RECOVERY.len() + 2
    }

    /// A free old position may fall naturally. A replacement must stand and have a clear sweep.
    fn resolve(
        &mut self,
        terrain: &AnimalTerrain<'_, '_>,
        record: AnimalRecord,
    ) -> Option<Vec3> {
        if !self.resume(terrain, record.position) {
            return None;
        }
        let view = terrain.reader.view();
        let collider = VoxelCollider::new(&view);
        let original = Animal::bounds_at(record.kind, record.position);
        for _ in 0..4 {
            let i = self.next;
            self.next += 1;
            let at = match i {
                0 => record.position,
                1 => record.last_safe,
                _ => {
                    record.position.floor()
                        + RECOVERY.get(i - 2)?.as_vec3()
                        + Vec3::new(0.5, Sweep::SKIN, 0.5)
                },
            };
            let delta = at - record.position;
            if delta.length_squared() > 25.
                || !Animal::fits_world(record.kind, at)
                || !terrain.ready(at)
            {
                continue;
            }
            let body = Animal::bounds_at(record.kind, at);
            if collider.separation(body) != Some(Vec3::ZERO) {
                continue;
            }
            if i == 0 {
                return Some(at);
            }
            // Sweeps ignore the initial penetration, but never an intervening wall.
            if (collider.sweep(original, delta).delta - delta).length_squared()
                > 1e-6
                || view.fluid_contact(body).wet
            {
                continue;
            }
            let down = collider.sweep(body, Vec3::NEG_Y * 0.61);
            // A valid test origin is insufficient if settling would leave the world.
            let stand = at + down.delta;
            if down.blocked.y && Animal::fits_world(record.kind, stand) {
                return Some(stand);
            }
        }
        None
    }
}

impl AnimalTerrain<'_, '_> {
    /// Never use an incomplete column's missing data as air, dry land or a floor.
    pub(super) fn ready(&self, position: Vec3) -> bool {
        self.map.0.ready(
            position
                .floor()
                .as_ivec3()
                .xz()
                .div_euclid(IVec2::splat(Chunk::SIZE)),
        )
    }
}

impl Animals {
    /// Drop all motion, path, connection and replication state on the owning side of the move.
    pub(super) fn park(&mut self, key: AnimalKey) {
        if let Some(animal) = self.active.remove(&key) {
            self.dormant.insert(key, animal.durable_record());
            if !animal.record.retained {
                self.recent.push_back(key);
            }
        }
    }

    /// Keep all interacted animals and only evict an ordinary record well outside sight.
    fn trim(&mut self, players: &[AnimalVisitor]) {
        while self.recent.len() > Self::CACHE {
            let Some(i) = self.recent.iter().position(|k| {
                self.dormant
                    .get(k)
                    .is_some_and(|r| nearest(r.position, players) > 80. * 80.)
            }) else {
                break;
            };
            if let Some(key) = self.recent.remove(i)
                && let Some(record) = self.dormant.remove(&key)
            {
                self.census.release(key, Census::cell(record.position));
                self.relocations.remove(&key);
                // A relocated animal can leave its birth cell within view when evicted.
                if players.iter().any(|v| Census::cell(v.position) == key.home)
                {
                    self.probes
                        .insert(key, Probe::builder().retry(u64::MAX).build());
                }
            }
        }
    }

    /// Gather each nearby cell once. Round-robin rank breaks competition between distant players.
    fn nearby(&self, players: &[AnimalVisitor]) -> Vec<([i32; 2], usize, f32)> {
        let mut cells = BTreeMap::new();
        for (index, visitor) in players.iter().enumerate() {
            let center = IVec2::from_array(Census::cell(visitor.position));
            for x in -1..=1 {
                for z in -1..=1 {
                    let cell = center + IVec2::new(x, z);
                    let lower = cell.as_vec2() * 64.;
                    let p = visitor.position.xz();
                    let dist = p.distance_squared(p.clamp(lower, lower + 64.));
                    if dist > 64. * 64. {
                        continue;
                    }
                    let rank = (index + players.len()
                        - self.turn % players.len())
                        % players.len();
                    let entry =
                        cells.entry(cell.to_array()).or_insert((rank, dist));
                    if dist < entry.1
                        || (dist.total_cmp(&entry.1).is_eq() && rank < entry.0)
                    {
                        *entry = (rank, dist);
                    }
                }
            }
        }
        let mut cells: Vec<_> = cells
            .into_iter()
            .map(|(key, (rank, dist))| (key, rank, dist))
            .collect();
        cells.sort_by(|a, b| {
            a.1.cmp(&b.1).then(a.2.total_cmp(&b.2)).then(a.0.cmp(&b.0))
        });
        cells
    }

    /// Restore parked records first, visiting only buckets adjacent to online players.
    fn wake(
        &mut self,
        cells: &[([i32; 2], usize, f32)],
        terrain: &AnimalTerrain<'_, '_>,
        players: &[AnimalVisitor],
        tick: u64,
    ) {
        let mut pending = Vec::new();
        for &(cell, rank, _) in cells {
            for &key in self.census.cells.get(&cell).into_iter().flatten() {
                if let Some(record) = self.dormant.get(&key) {
                    let distance = nearest(record.position, players);
                    if distance <= 64. * 64. && terrain.ready(record.position) {
                        pending.push((rank, distance, key, *record));
                    }
                }
            }
        }
        pending.sort_by(|a, b| {
            a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)).then(a.2.cmp(&b.2))
        });
        for (_, _, key, mut record) in pending {
            // Reserve a bounded live slot for each ordinary pre-restart life. Its own
            // wake exchanges that reservation for a real body even at full capacity.
            if self.active.len() + self.pending.len() >= Self::MAX_ACTIVE
                && !self.pending.contains_key(&key)
            {
                continue;
            }
            let recovery = self.relocations.entry(key).or_default();
            let Some(position) = recovery.resolve(terrain, record) else {
                continue;
            };
            if !self.census.transfer(key, record.position, position) {
                recovery.next = 0;
                continue;
            }
            record.position = position;
            self.dormant.remove(&key);
            self.relocations.remove(&key);
            // Release either the startup reservation or the ordinary cache slot.
            if !record.retained && self.pending.remove(&key).is_none() {
                self.recent.retain(|k| *k != key);
            }
            self.active.insert(
                key,
                Animal::builder().record(record).started(tick).build(),
            );
        }
    }

    /// One authoritative tick of admission and retirement with a single global probe budget.
    pub fn step(
        &mut self,
        terrain: &AnimalTerrain<'_, '_>,
        players: &[AnimalVisitor],
        tick: u64,
    ) {
        self.stats = WildlifeStats::default();
        let mut leaving = Vec::new();
        for (&key, animal) in &mut self.active {
            animal.record.feed_cooldown =
                animal.record.feed_cooldown.saturating_sub(1);
            animal.far_ticks =
                if nearest(animal.position(), players) > 80. * 80. {
                    animal.far_ticks + 1
                } else {
                    0
                };
            if animal.far_ticks >= Self::RETIRE_TICKS
                || !terrain.ready(animal.position())
            {
                leaving.push(key);
            }
        }
        for key in leaving {
            self.park(key);
        }
        // Empty startup ticks are not evidence that the last players moved away.
        // Apply normal distance hysteresis only after someone is actually online.
        if !players.is_empty() {
            self.pending.retain(|key, far_ticks| {
                let Some(record) = self.dormant.get(key) else {
                    return false;
                };
                if nearest(record.position, players) > 80. * 80. {
                    *far_ticks += 1;
                } else {
                    *far_ticks = 0;
                }
                if *far_ticks < Self::RETIRE_TICKS {
                    return true;
                }
                self.recent.push_back(*key);
                false
            });
        }
        let cells = self.nearby(players);
        let visible: BTreeSet<_> = cells.iter().map(|c| c.0).collect();
        self.probes.retain(|key, _| visible.contains(&key.home));
        self.relocations.retain(|key, _| {
            self.dormant
                .get(key)
                .is_some_and(|r| visible.contains(&Census::cell(r.position)))
        });
        self.wake(&cells, terrain, players, tick);
        self.trim(players);
        self.turn = self.turn.wrapping_add(1);
        if self.recent.len() <= Self::CACHE
            && self.active.len() + self.pending.len() < Self::MAX_ACTIVE
        {
            self.populate(&cells, terrain, players, tick);
        }
        // Every decision sees the same settled player and terrain snapshot.
        self.decide(terrain, players, tick);
        self.navigate(terrain, tick);
        self.advance(terrain, players, tick);
    }

    /// Try no more than four distinct points across all players and all incomplete surveys.
    fn populate(
        &mut self,
        cells: &[([i32; 2], usize, f32)],
        terrain: &AnimalTerrain<'_, '_>,
        players: &[AnimalVisitor],
        tick: u64,
    ) {
        for &(home, _, _) in cells {
            for slot in 0..=1 {
                if self.stats.candidates == 4
                    || self.stats.probe_reads >= 4096
                    || self.active.len() + self.pending.len()
                        == Self::MAX_ACTIVE
                {
                    return;
                }
                let key = AnimalKey { home, slot };
                if !key.valid()
                    || self.active.contains_key(&key)
                    || self.dormant.contains_key(&key)
                {
                    continue;
                }
                let probe = self.probes.entry(key).or_default();
                if probe.retry > tick {
                    continue;
                }
                let Some(record) =
                    probe.advance(key, terrain, players, tick, &mut self.stats)
                else {
                    continue;
                };
                if self.active.values().any(|animal| {
                    animal.position().distance_squared(record.position) < 4.
                }) || !self.census.admit(key, record.position)
                {
                    probe.reject(tick);
                    continue;
                }
                self.probes.remove(&key);
                self.active.insert(
                    key,
                    Animal::builder().record(record).started(tick).build(),
                );
            }
        }
    }
}
