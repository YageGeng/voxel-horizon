//! A local survey of accepted water meshes, independent of the server and of particle settings.

use std::collections::{HashMap, HashSet};

use bevy::{ecs::system::SystemParam, prelude::*};
use voxel_chunk::{Biome, Chunk, ChunkPos};
use voxel_mesh::WaterFlow;
use voxel_scene::{WaterFlows, WaterImpacts};
use voxel_world::{ChunkMap, ReadVoxels, VoxelReader};

/// Three layers, each with its own spatial scale and saturation point.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(super) enum Cue {
    Stream,
    River,
    Waterfall,
}

impl Cue {
    /// Return the packed event name so only new voices need to parse an id.
    pub(super) fn event(self) -> &'static str {
        match self {
            Self::Stream => "horizon:ambient.stream",
            Self::River => "horizon:ambient.river",
            Self::Waterfall => "horizon:ambient.waterfall",
        }
    }

    /// Soft edges let a player walk out of earshot before a voice retires.
    fn range(self) -> f32 {
        match self {
            Self::Stream => 20.,
            Self::River => 30.,
            Self::Waterfall => 44.,
        }
    }

    /// Saturate correlated cells at the layer's peak instead of summing their gains.
    fn amplitude(self, mass: f32) -> f32 {
        let (peak, half_power) = match self {
            Self::Stream => (0.32, 5.),
            Self::River => (0.36, 8.),
            Self::Waterfall => (0.84, 4.),
        };
        peak * (mass / (mass + half_power)).sqrt()
    }
}

/// World-anchored clusters keep their identity across edits and camera movements.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(super) struct Site {
    pub(super) cue: Cue,
    pub(super) tile: [i32; 3],
}

/// The position and total contribution of a group of nearby water cells.
#[derive(Clone, Copy, Debug)]
pub(super) struct Emitter {
    pub(super) site: Site,
    pub(super) point: Vec3,
    mass: f32,
}

impl Emitter {
    // All three layers use the same rolloff relative to their individual ranges.
    const DISTANCE_ROLLOFF: f32 = 8.;

    /// Incorporate a cell or another nearby patch without summing large world coordinates.
    fn merge(&mut self, point: Vec3, mass: f32) {
        self.mass += mass;
        self.point += (point - self.point) * (mass / self.mass);
    }

    /// Apply distance once to the cue's saturated amplitude for ranking and playback.
    pub(super) fn gain(self, eye: Vec3) -> f32 {
        let cue = self.site.cue;
        let d = eye.distance_squared(self.point) / cue.range().powi(2);
        let spread =
            (1. - d).max(0.).powi(2) / (1. + Self::DISTANCE_ROLLOFF * d);
        cue.amplitude(self.mass) * spread
    }
}

/// Temporary bins and the small set of sources that survive the hearing budget.
#[derive(Default)]
pub(super) struct SoundField {
    bins: HashMap<Site, Emitter>,
    ranked: Vec<(f32, Emitter)>,
    pub(super) selected: Vec<Emitter>,
}

impl SoundField {
    /// Leave two of the six mixer slots free for overlapping departures and arrivals.
    pub(super) const LIMIT: usize = 4;
    const WATERFALL_LIMIT: usize = 2;
    const TILE_SIZE: f32 = 8.;
    const MERGE_RADIUS: f32 = 5.;
    const AUDIBILITY_THRESHOLD: f32 = 0.004;
    const INCUMBENT_BONUS: f32 = 1.15;

    // Mass sets the total contribution. Rush assigns a fraction of it to the river layer.
    const SOURCE_MASS: f32 = 0.48;
    const SOURCE_RUSH: f32 = 0.36;
    const FALLING_MASS: f32 = 1.15;
    const BASE_DEPTH: f32 = 0.15;
    const BASE_SLOPE: f32 = 0.8;
    const DEPTH_RUSH: f32 = 0.2;
    const SLOPE_RUSH: f32 = 1.5;

    /// Offset the grid by half a tile so cells on opposite sides of a chunk
    /// boundary share one voice. The second pass handles the tile edges.
    pub(super) fn add(&mut self, cue: Cue, point: Vec3, mass: f32) {
        if mass <= 0. {
            return;
        }
        let tile = (point / Self::TILE_SIZE + Vec3::splat(0.5))
            .floor()
            .as_ivec3()
            .to_array();
        let site = Site { cue, tile };
        self.bins
            .entry(site)
            .and_modify(|e| e.merge(point, mass))
            .or_insert(Emitter { site, point, mass });
    }

    /// Blend aerated runoff into a denser rush as the water deepens or rolls
    /// downhill. Only the replicated river biome can activate a flat source patch.
    pub(super) fn flow(
        &mut self,
        flow: WaterFlow,
        biome: Option<Biome>,
        weight: f32,
    ) {
        let level = flow.level;
        let (mass, rush) = if level.is_source() {
            if biome != Some(Biome::RiverValley) {
                return;
            }
            // Natural channels are carved from level sources. A sparse river
            // sample represents four cells but carries only a gentle base current.
            (Self::SOURCE_MASS, Self::SOURCE_RUSH)
        } else if level.is_falling() {
            (Self::FALLING_MASS, 1.)
        } else {
            let depth = level.height();
            let slope = flow.slope;
            (
                (Self::BASE_DEPTH + depth) * (Self::BASE_SLOPE + slope),
                (Self::DEPTH_RUSH * depth + Self::SLOPE_RUSH * slope).min(1.),
            )
        };
        let point = flow.cell.as_vec3() + Vec3::new(0.5, level.height(), 0.5);
        self.add(Cue::Stream, point, weight * mass * (1. - rush));
        self.add(Cue::River, point, weight * mass * rush);
    }

    /// Rank by actual audible level, giving incumbents a small margin against
    /// ties. Coordinate ordering makes selection independent of hash iteration.
    pub(super) fn select(&mut self, eye: Vec3, unavailable: &HashSet<Cue>) {
        for (_, emitter) in self.bins.drain() {
            let gain = emitter.gain(eye);
            if gain < Self::AUDIBILITY_THRESHOLD
                || unavailable.contains(&emitter.site.cue)
            {
                continue;
            }
            let held = self.selected.iter().any(|old| old.site == emitter.site);
            let score = if held {
                gain * Self::INCUMBENT_BONUS
            } else {
                gain
            };
            self.ranked.push((score, emitter));
        }
        self.ranked.sort_unstable_by(|(s, a), (t, b)| {
            t.total_cmp(s).then_with(|| a.site.cmp(&b.site))
        });
        self.selected.clear();
        let mut landings = 0;
        for (_, candidate) in self.ranked.drain(..) {
            let cue = candidate.site.cue;
            // A sheet straddling a tile edge should not spend two slots on
            // almost coincident sources. Hold onto the stronger site's identity.
            if let Some(group) = self.selected.iter_mut().find(|e| {
                e.site.cue == cue
                    && e.point.distance_squared(candidate.point)
                        < Self::MERGE_RADIUS.powi(2)
            }) {
                group.merge(candidate.point, candidate.mass);
            } else if self.selected.len() < Self::LIMIT
                && (cue != Cue::Waterfall || landings < Self::WATERFALL_LIMIT)
            {
                // Reserve room for the curtain and runoff at wide, stepped falls.
                landings += usize::from(cue == Cue::Waterfall);
                self.selected.push(candidate);
            }
        }
    }
}

/// Only the nearby client chunk index, accepted meshes and replicated blocks are read.
#[derive(SystemParam)]
pub(super) struct WaterScene<'w, 's> {
    map: Res<'w, ChunkMap>,
    reader: VoxelReader<'w, 's>,
    regions: Query<
        'w,
        's,
        (Option<&'static WaterFlows>, Option<&'static WaterImpacts>),
    >,
}

impl WaterScene<'_, '_> {
    // Bound both the vertical walk and the number of landings per surveyed chunk.
    const MAX_FALL_HEIGHT: i32 = 16;
    const IMPACTS_PER_CHUNK: usize = 20;

    /// A dry-bed impact owns the lowest falling cell. A pool impact owns
    /// the non-falling receiver one cell below it. Stop at holes and unloaded seams.
    pub(super) fn fall_height(&self, cell: IVec3) -> usize {
        let world = self.reader.view();
        let registry = self.reader.registry();
        let Some(id) = world.block(cell) else {
            return 0;
        };
        let Some(level) = registry.state(id).fluid else {
            return 0;
        };
        let foot = if level.is_falling() {
            cell
        } else {
            cell + IVec3::Y
        };
        (0..Self::MAX_FALL_HEIGHT)
            .take_while(|dy| {
                world.block(foot + IVec3::Y * *dy).is_some_and(|above| {
                    registry.same_block(id, above)
                        && registry
                            .state(above)
                            .fluid
                            .is_some_and(|l| l.is_falling())
                })
            })
            .count()
    }

    /// Visit at most four chunks per axis through direct index lookups.
    /// Mesh swaps and evictions automatically replace the survey's inputs.
    pub(super) fn sample(&self, eye: Vec3, field: &mut SoundField) {
        let radius = Cue::Waterfall.range();
        let (ChunkPos(lower), _) =
            ChunkPos::from_world((eye - radius).floor().as_ivec3());
        let (ChunkPos(upper), _) =
            ChunkPos::from_world((eye + radius).floor().as_ivec3());
        for x in lower.x..=upper.x {
            for z in lower.z..=upper.z {
                for y in lower.y..=upper.y {
                    self.collect(ChunkPos(IVec3::new(x, y, z)), eye, field);
                }
            }
        }
    }

    /// Bound work even for artificial walls of water. Strided samples stand
    /// in for the skipped mass, keeping a large sheet audible across revisions.
    fn collect(&self, chunk: ChunkPos, eye: Vec3, field: &mut SoundField) {
        let Some(&entity) = self.map.0.get(&chunk) else {
            return;
        };
        let Ok((flows, impacts)) = self.regions.get(entity) else {
            return;
        };
        let min = chunk.origin().as_vec3();
        let nearest = eye.clamp(min, min + Vec3::splat(Chunk::SIZE as f32));
        if let Some(flows) = flows
            && nearest.distance_squared(eye) < Cue::River.range().powi(2)
        {
            let biomes = self.map.0.biomes(chunk.0.xz());
            // Workers already reserved the first slots for active currents.
            for (flow, weight) in flows.samples() {
                let biome = biomes.map(|b| b.at(flow.cell.x, flow.cell.z));
                field.flow(flow, biome, weight);
            }
        }
        // Reuse spray's exact landings and offsets, including those
        // whose upstream curtain lives in a different mesh.
        if let Some(impacts) = impacts {
            let stride =
                impacts.0.len().div_ceil(Self::IMPACTS_PER_CHUNK).max(1);
            for site in impacts.0.iter().step_by(stride) {
                let point =
                    site.cell.as_vec3() + Vec3::splat(0.5) + site.offset;
                if point.distance_squared(eye) < Cue::Waterfall.range().powi(2)
                {
                    let height = self.fall_height(site.cell);
                    field.add(Cue::Waterfall, point, (height * stride) as f32);
                }
            }
        }
    }
}
