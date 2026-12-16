//! Authoritative wildlife. Only active lives need movement state or a replication ID.

mod behavior;
mod habitat;
mod motion;
mod navigation;
mod population;

use std::collections::{BTreeMap, HashMap, VecDeque};

use bevy::{ecs::system::SystemParam, prelude::*};
use serde::{Deserialize, Serialize};
use typed_builder::TypedBuilder;
use voxel_assets::AnimalFoods;
use voxel_block::Aabb;
use voxel_chunk::{Chunk, ChunkPos};
use voxel_core::{AnimalAction, AnimalKind};

use crate::{ChunkMap, Generator, SaveError, VoxelReader};
use habitat::Probe;
use population::{Census, Relocation};

/// Birth coordinates never change when an animal crosses a region or is led to a camp.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct AnimalKey {
    pub home: [i32; 2],
    pub slot: u8,
}

impl AnimalKey {
    /// One slot everywhere and a second on even checkerboard cells give 96 per region.
    fn valid(self) -> bool {
        let [x, z] = self.home;
        let range = i32::MIN / 64..=i32::MAX / 64;
        range.contains(&x)
            && range.contains(&z)
            && (self.slot == 0
                || (self.slot == 1 && (x + z).rem_euclid(2) == 0))
    }

    /// Keep all behavior randomness separate from terrain and the eight birth samples.
    fn sample(self, generator: &Generator, counter: u64) -> u64 {
        generator.0.animal_sample(
            self.home,
            900u64
                .wrapping_add(counter.wrapping_mul(2))
                .wrapping_add(u64::from(self.slot)),
        )
    }
}

/// Detached checkpoint data for importing or exporting a wildlife population.
/// [`Animals::try_from`] validates all records and rebuilds occupancy before any life can wake.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, TypedBuilder)]
#[serde(deny_unknown_fields)]
pub struct AnimalRecord {
    pub home: [i32; 2],
    pub slot: u8,
    pub kind: AnimalKind,
    pub position: Vec3,
    pub yaw: f32,
    pub last_safe: Vec3,
    pub roam_center: Vec3,
    #[builder(default)]
    pub retained: bool,
    #[builder(default)]
    pub feed_cooldown: u16,
    /// Only ordinary parked lives carry a rank. Active and retained lives are unranked.
    #[builder(default)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parked_order: Option<u16>,
}

impl AnimalRecord {
    /// Reconstruct the complete identity rather than a truncated hash of the home cell.
    pub fn key(&self) -> AnimalKey {
        AnimalKey {
            home: self.home,
            slot: self.slot,
        }
    }

    /// Validate positions before float-to-integer casts can saturate at a world boundary.
    fn valid(&self) -> bool {
        self.key().valid()
            && self.yaw.is_finite()
            && self.feed_cooldown <= AnimalAction::FEED_COOLDOWN
            && !(self.retained && self.parked_order.is_some())
            && [self.position, self.last_safe, self.roam_center]
                .into_iter()
                .all(|p| Animal::fits_world(self.kind, p))
    }
}

/// A simulation lifetime. The server allocates a fresh network ID after every wake.
#[derive(TypedBuilder)]
// Import detached records through Animals so a live body cannot skip validation and admission.
#[builder(builder_method(vis = "pub(self)"), builder_type(vis = "pub(self)"))]
pub struct Animal {
    record: AnimalRecord,
    // A parked record never owns a search frontier, route or awareness of a visitor.
    #[builder(default, setter(skip))]
    nav: navigation::Navigation,
    #[builder(default, setter(skip))]
    brain: behavior::Brain,
    // A contact sampled during decisions is valid only until this tick's first displacement.
    #[builder(default, setter(skip))]
    water: Option<navigation::Water>,
    #[builder(default)]
    far_ticks: u16,
    #[builder(default)]
    pub replication_id: Option<u64>,
    #[builder(default)]
    pub velocity: Vec3,
    #[builder(default)]
    pub action: AnimalAction,
    pub started: u64,
}

impl Animal {
    /// Identify a mutable live body without exposing its record or relying on a transient network ID.
    pub fn key(&self) -> AnimalKey {
        self.record.key()
    }

    /// Return the species shared by the physical body, diet and display rig.
    pub fn kind(&self) -> AnimalKind {
        self.record.kind
    }

    /// Return the feet origin, independent of body height and animation phase.
    pub fn position(&self) -> Vec3 {
        self.record.position
    }

    /// Return model heading in radians relative to negative Z.
    pub fn yaw(&self) -> f32 {
        self.record.yaw
    }

    /// Share the square physical footprint between movement and placement transactions.
    pub fn bounds_at(kind: AnimalKind, feet: Vec3) -> Aabb {
        let size = kind.size();
        let min = feet - size.with_y(0.) * 0.5;
        Aabb {
            min,
            max: min + size,
        }
    }

    /// Outside-world blocks read as air. Require the entire body to fit before any sweep,
    /// including a saved refuge that might later become the animal's current position.
    fn fits_world(kind: AnimalKind, feet: Vec3) -> bool {
        feet.is_finite()
            && feet.x.abs() < i32::MAX as f32
            && feet.z.abs() < i32::MAX as f32
            && feet.y >= (ChunkPos::MIN_Y * Chunk::SIZE) as f32
            && feet.y + kind.size().y <= (ChunkPos::MAX_Y * Chunk::SIZE) as f32
    }

    /// A live leader cannot survive parking or restart. Preserve its verified destination
    /// without mutating the active lead when an autosave merely observes it.
    fn durable_record(&self) -> AnimalRecord {
        let mut record = self.record;
        if record.retained && self.following().is_some() {
            record.roam_center = record.last_safe;
        }
        record
    }

    pub const REACH: f32 = 3.5;

    /// Select the nearest candidate together with its caller-owned metadata. A tolerance-only
    /// hit also returns the ray to the ordinary box, which the authority must recast strictly.
    pub fn pick<T>(
        ray: voxel_physics::Ray,
        block: Option<f32>,
        candidates: impl IntoIterator<Item = (u64, AnimalKind, Vec3, T)>,
        tolerance: f32,
    ) -> Option<(T, Option<voxel_physics::Ray>)> {
        let ray = ray.normalized()?;
        candidates
            .into_iter()
            .filter_map(|(id, kind, feet, data)| {
                let mut bounds = Self::bounds_at(kind, feet);
                let extra = Vec3::new(0.08, 0., 0.08);
                bounds.min -= extra;
                bounds.max += extra;
                let (distance, corrected) =
                    if let Some((entry, _)) = ray.enter(&bounds) {
                        (entry, None)
                    } else {
                        if tolerance <= 0. {
                            return None;
                        }
                        let margin = Vec3::splat(tolerance.min(0.08));
                        let (entry, _) = ray.enter(&Aabb {
                            min: bounds.min - margin,
                            max: bounds.max + margin,
                        })?;
                        // Aim just inside the real face so rounding at a corner cannot turn
                        // a valid witness into a tangent miss on the second slab intersection.
                        let point = (ray.origin + ray.dir * entry).clamp(
                            bounds.min + Vec3::splat(0.0001),
                            bounds.max - Vec3::splat(0.0001),
                        );
                        let dir = point - ray.origin;
                        (
                            dir.length(),
                            Some(voxel_physics::Ray {
                                origin: ray.origin,
                                dir,
                            }),
                        )
                    };
                (distance <= Self::REACH
                    && block.is_none_or(|limit| distance < limit))
                .then_some((distance, id, data, corrected))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)))
            .map(|(_, _, data, corrected)| (data, corrected))
    }

    /// Return this active body's current occupancy for authoritative edits.
    pub fn bounds(&self) -> Aabb {
        Self::bounds_at(self.kind(), self.position())
    }

    /// Expose the remaining shared cooldown without leaking the feeding player's identity.
    pub fn cooldown(&self) -> u16 {
        self.record.feed_cooldown
    }
}

/// A connection's settled feet and eligible main hand. Menus suppress food attraction.
#[derive(Clone, Copy, Debug)]
pub struct AnimalVisitor {
    pub id: u64,
    pub position: Vec3,
    pub hand: Option<u16>,
}

/// Counts bounded units of work, independently of the hardware and the render rate.
#[derive(Clone, Copy, Debug, TypedBuilder)]
#[builder(field_defaults(default))]
pub struct WildlifeStats {
    pub candidates: usize,
    pub probe_reads: usize,
    pub perceptions: usize,
    pub expansions: usize,
    pub neighbors: usize,
    pub jumps: usize,
    pub waiting: usize,
    pub searches: usize,
}

/// Only the server supplies visitors. Reading this context cannot create a streaming anchor.
#[derive(SystemParam, TypedBuilder)]
pub struct AnimalTerrain<'w, 's> {
    reader: VoxelReader<'w, 's>,
    map: Res<'w, ChunkMap>,
    revisions: Query<'w, 's, &'static crate::ChunkRevision>,
    // Reinstalled edits have fresh revisions but retain their persisted provenance.
    edited: Query<'w, 's, (), With<crate::Edited>>,
    generator: Res<'w, Generator>,
    foods: Res<'w, AnimalFoods>,
}

/// Active and dormant maps own disjoint records. Only the spatial index sees both.
#[derive(Resource, TypedBuilder)]
#[builder(builder_method(vis = "pub(self)"), builder_type(vis = "pub(self)"))]
pub struct Animals {
    #[builder(default, setter(skip))]
    active: BTreeMap<AnimalKey, Animal>,
    #[builder(default, setter(skip))]
    dormant: HashMap<AnimalKey, AnimalRecord>,
    #[builder(default, setter(skip))]
    recent: VecDeque<AnimalKey>,
    // Ordinary lives active at save reserve their slots until visitors can actually return.
    #[builder(default, setter(skip))]
    pending: BTreeMap<AnimalKey, u16>,
    #[builder(default, setter(skip))]
    census: Census,
    #[builder(default, setter(skip))]
    probes: BTreeMap<AnimalKey, Probe>,
    #[builder(default, setter(skip))]
    relocations: HashMap<AnimalKey, Relocation>,
    #[builder(default, setter(skip))]
    turn: usize,
    #[builder(default, setter(skip))]
    pub stats: WildlifeStats,
}

impl Default for WildlifeStats {
    /// Use the same zeroed work counters for resource initialization and every fixed tick.
    fn default() -> Self {
        Self::builder().build()
    }
}

impl WildlifeStats {
    /// Keep independent high-water marks for each budget across a server or benchmark window.
    pub fn observe(&mut self, tick: Self) {
        self.candidates = self.candidates.max(tick.candidates);
        self.probe_reads = self.probe_reads.max(tick.probe_reads);
        self.perceptions = self.perceptions.max(tick.perceptions);
        self.expansions = self.expansions.max(tick.expansions);
        self.neighbors = self.neighbors.max(tick.neighbors);
        self.jumps = self.jumps.max(tick.jumps);
        self.waiting = self.waiting.max(tick.waiting);
        self.searches = self.searches.max(tick.searches);
    }
}

impl Default for Animals {
    /// Build fresh, disjoint ownership maps on both Bevy initialization and world exit.
    fn default() -> Self {
        Self::builder().build()
    }
}

impl Animals {
    pub const MAX_ACTIVE: usize = 128;
    const CACHE: usize = 256;
    // Retirement is independent of the duration shared by feeding and the HUD.
    const RETIRE_TICKS: u16 = 150;

    /// Enumerate only the small live population for replication and placement.
    pub fn active(&self) -> &BTreeMap<AnimalKey, Animal> {
        &self.active
    }

    /// Assign replication IDs or settle a validated interaction without changing ownership.
    pub fn live_mut(&mut self) -> impl Iterator<Item = &mut Animal> {
        self.active.values_mut()
    }

    /// Count parked records without touching distant spatial buckets.
    pub fn dormant_count(&self) -> usize {
        self.dormant.len()
    }

    /// Merge the two lifetimes once at the same checkpoint boundary as inventory settlement.
    /// Returns validated copies in birth-key order. Editing them cannot alter the live census.
    pub fn snapshot(&self) -> Result<Vec<AnimalRecord>, SaveError> {
        // Validate before serialization so both direct saves and async checkpoints fail closed.
        let ordinary = self
            .active
            .values()
            .filter(|life| !life.record.retained)
            .count();
        if self.active.len() + self.pending.len() > Self::MAX_ACTIVE
            || self.recent.len() + self.pending.len() + ordinary
                > Self::CACHE + Self::MAX_ACTIVE
        {
            return Err(SaveError::Corrupt(
                "animal cache exceeds its capacity".into(),
            ));
        }
        let mut records =
            Vec::with_capacity(self.active.len() + self.dormant.len());
        records.extend(self.active.values().map(Animal::durable_record));
        records.extend(self.dormant.values().filter(|r| r.retained).copied());
        // A parked rank is present only on the disk copy. A second startup save must
        // keep pending lives unranked while their columns are still unavailable.
        for (i, key) in
            self.recent.iter().chain(self.pending.keys()).enumerate()
        {
            let mut record = *self.dormant.get(key).ok_or_else(|| {
                SaveError::Corrupt(format!("missing parked animal {key:?}"))
            })?;
            if i < self.recent.len() {
                record.parked_order = Some(i as u16);
            }
            records.push(record);
        }
        records.sort_unstable_by_key(AnimalRecord::key);
        if records.len() != self.active.len() + self.dormant.len()
            // The existing sparse census proves capacity without reindexing the world.
            || !records.iter().all(|record| record.valid() && self.census.contains(record))
            || records
                .array_windows()
                .any(|[left, right]| left.key() == right.key())
        {
            return Err(SaveError::Corrupt("invalid wildlife snapshot".into()));
        }
        Ok(records)
    }

    /// Reject a disabled species before creating a writer or accepting a connection.
    pub(crate) fn check_diets(
        &self,
        foods: &AnimalFoods,
    ) -> Result<(), SaveError> {
        if let Some(record) = self
            .dormant
            .values()
            .find(|r| foods.diet(r.kind).is_empty())
        {
            return Err(SaveError::Corrupt(format!(
                "saved {} requires its animal food tag",
                record.kind.name()
            )));
        }
        Ok(())
    }

    /// Stop immediately after an unload, even during frames without a fixed tick.
    pub(crate) fn park_unloaded(
        mut animals: ResMut<'_, Self>,
        map: Res<'_, ChunkMap>,
    ) {
        let unloaded: Vec<_> = animals
            .active
            .iter()
            .filter_map(|(&key, animal)| {
                let column = animal
                    .position()
                    .floor()
                    .as_ivec3()
                    .xz()
                    .div_euclid(IVec2::splat(Chunk::SIZE));
                (!map.0.ready(column)).then_some(key)
            })
            .collect();
        for key in unloaded {
            animals.park(key);
        }
    }
}

impl TryFrom<Vec<AnimalRecord>> for Animals {
    type Error = SaveError;

    /// Rebuild sparse occupancy before the first probe can reuse an existing birth slot.
    fn try_from(records: Vec<AnimalRecord>) -> Result<Self, SaveError> {
        let mut result = Self::builder().build();
        let mut parked = Vec::new();
        for mut record in records {
            let key = record.key();
            if !record.valid()
                || result.dormant.contains_key(&key)
                || !result.census.admit(key, record.position)
            {
                return Err(SaveError::Corrupt(format!(
                    "invalid, duplicate or over-capacity animal {key:?}"
                )));
            }
            if let Some(rank) = record.parked_order.take() {
                parked.push((rank, key));
            } else if !record.retained {
                result.pending.insert(key, 0);
            }
            result.dormant.insert(key, record);
        }
        // Nearby blocked lives can temporarily occupy the overflow, but no more than
        // one live population may be waiting for installation at startup.
        if result.pending.len() > Self::MAX_ACTIVE
            || result.pending.len() + parked.len()
                > Self::CACHE + Self::MAX_ACTIVE
        {
            return Err(SaveError::Corrupt(
                "too many ordinary animal records".into(),
            ));
        }
        parked.sort_unstable();
        for (rank, key) in parked {
            if usize::from(rank) != result.recent.len() {
                return Err(SaveError::Corrupt(
                    "invalid animal cache order".into(),
                ));
            }
            result.recent.push_back(key);
        }
        Ok(result)
    }
}
