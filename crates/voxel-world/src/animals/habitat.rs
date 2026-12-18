//! Coordinate-addressed birth probes read installed terrain only, never generating a column.

use std::sync::LazyLock;

use super::*;
use crate::ReadVoxels;
use voxel_block::BlockId;
use voxel_chunk::Biome;
use voxel_physics::{Sweep, VoxelCollider};

/// Visit the bank before searching farther into woodland. Stable ties matter on chunk edges.
static OFFSETS: LazyLock<Vec<IVec2>> = LazyLock::new(|| {
    let mut cells: Vec<_> = (-6..=6)
        .flat_map(|x| (-6..=6).map(move |z| IVec2::new(x, z)))
        .filter(|offset| offset.length_squared() <= 36)
        .collect();
    cells.sort_by_key(|delta| (delta.length_squared(), delta.x, delta.y));
    cells
});

/// A paused point retains its own scan cursor, so late neighbors cannot reroll a slot.
#[derive(TypedBuilder)]
pub(super) struct Probe {
    #[builder(default)]
    attempt: u8,
    #[builder(default)]
    pub(super) retry: u64,
    #[builder(default)]
    surface: Option<IVec3>,
    #[builder(default)]
    cursor: usize,
    #[builder(default)]
    woodland: Option<(IVec3, BlockId)>,
}

/// Distinguish a known bad point from a column still being installed.
enum Site {
    Wait,
    Reject,
    Spawn(AnimalKind, Vec3),
}

impl Default for Probe {
    /// Start a fresh survey through the same builder used after rejecting a point.
    fn default() -> Self {
        Self::builder().build()
    }
}

impl Probe {
    /// Convert the pair of independent channels into a position inset from the cell edges.
    fn point(&self, key: AnimalKey, generator: &Generator) -> IVec2 {
        let channel =
            800 + 32 * u64::from(key.slot) + 2 * u64::from(self.attempt);
        let offset = |index| {
            (generator.0.animal_sample(key.home, index) % 56) as i32 + 4
        };
        IVec2::from_array(key.home) * 64
            + IVec2::new(offset(channel), offset(channel + 1))
    }

    /// Advance at most one point; eight definite failures put this birth slot on cooldown.
    pub(super) fn advance(
        &mut self,
        key: AnimalKey,
        terrain: &AnimalTerrain<'_, '_>,
        visitors: &[AnimalVisitor],
        tick: u64,
        stats: &mut WildlifeStats,
    ) -> Option<AnimalRecord> {
        stats.candidates += 1;
        let point = self.point(key, &terrain.generator);
        let planar = visitors
            .iter()
            .map(|v| v.position.xz().distance_squared(point.as_vec2() + 0.5))
            .fold(f32::INFINITY, f32::min);
        let site = if planar > 64. * 64. {
            Site::Reject
        } else {
            self.inspect(point, terrain, stats)
        };
        match site {
            Site::Spawn(kind, position)
                if (12. * 12. ..=64. * 64.)
                    .contains(&nearest(position, visitors)) =>
            {
                let yaw = (key.sample(&terrain.generator, 0) >> 40) as f32
                    * (std::f32::consts::TAU / 16_777_216.);
                Some(
                    AnimalRecord::builder()
                        .home(key.home)
                        .slot(key.slot)
                        .kind(kind)
                        .position(position)
                        .last_safe(position)
                        .roam_center(position)
                        .yaw(yaw)
                        .build(),
                )
            },
            Site::Wait => {
                // Give other ready cells a turn while the missing columns arrive.
                self.retry = tick + 2;
                None
            },
            _ => {
                self.reject(tick);
                None
            },
        }
    }

    /// Release all evidence from the previous candidate, including partial tree surveys.
    pub(super) fn reject(&mut self, tick: u64) {
        let next = self.attempt + 1;
        *self = Self::builder()
            .attempt(next % 8)
            .retry(tick + if next == 8 { 900 } else { 1 })
            .build();
    }

    /// Search installed bank and canopy lines in distance order. None pauses the current
    /// point instead of skipping an unloaded line or starting another candidate.
    fn survey(
        &mut self,
        terrain: &AnimalTerrain<'_, '_>,
        ground: IVec3,
        forest: bool,
        stats: &mut WildlifeStats,
    ) -> Option<bool> {
        let view = terrain.reader.view();
        let map = &terrain.map.0;
        let point = ground.xz();
        let registry = terrain.reader.registry();
        let roles = &terrain.generator.config().blocks;
        // Reserve a line for the live sky check and, when needed, one for a prior tree.
        let lines = if self.woodland.is_some() { 6 } else { 7 };
        let mut bank = false;
        for _ in 0..lines {
            let Some(&offset) = OFFSETS.get(self.cursor) else {
                break;
            };
            if offset.length_squared() > 9
                && (!forest || self.woodland.is_some())
            {
                break;
            }
            // Reserve the complete line and final clearance test before starting it.
            if stats.probe_reads + 48 > 4096 {
                return None;
            }
            let p = point + offset;
            let other = map.biome(p.x, p.y)?;
            let water = offset.length_squared() <= 9
                && matches!(other, Biome::RiverValley | Biome::Lake);
            if water || (forest && self.woodland.is_none()) {
                if !map.ready(p.div_euclid(IVec2::splat(Chunk::SIZE))) {
                    return None;
                }
                let high = if forest && self.woodland.is_none() {
                    14
                } else {
                    3
                };
                for y in -2..=high {
                    stats.probe_reads += 1;
                    let cell = IVec3::new(p.x, ground.y + y, p.y);
                    let id = view.block(cell)?;
                    if id == BlockId::AIR {
                        continue;
                    }
                    if water
                        && y <= 3
                        && registry
                            .state(id)
                            .fluid
                            .is_some_and(|level| !level.is_falling())
                    {
                        bank = true;
                        break;
                    }
                    let name = &registry.block_of(id).name;
                    if forest
                        && roles.woodland.values().any(|tree| {
                            &tree.log == name || &tree.leaves == name
                        })
                    {
                        self.woodland = Some((cell, id));
                    }
                }
            }
            self.cursor += 1;
            if bank {
                break;
            }
        }
        if !bank
            && OFFSETS.get(self.cursor).is_some_and(|offset| {
                offset.length_squared() <= 9
                    || (forest && self.woodland.is_none())
            })
        {
            return None;
        }
        Some(bank)
    }

    /// Inspect at most eight vertical lines per visit and revalidate the body on completion.
    fn inspect(
        &mut self,
        point: IVec2,
        terrain: &AnimalTerrain<'_, '_>,
        stats: &mut WildlifeStats,
    ) -> Site {
        let map = &terrain.map.0;
        let column = point.div_euclid(IVec2::splat(Chunk::SIZE));
        if !map.ready(column) {
            return Site::Wait;
        }
        let Some(biome) = map.biome(point.x, point.y) else {
            return Site::Wait;
        };
        let view = terrain.reader.view();
        let registry = terrain.reader.registry();
        let roles = &terrain.generator.config().blocks;
        let forest = matches!(biome, Biome::Forest | Biome::MixedForest);
        let grassland = matches!(biome, Biome::Savanna | Biome::Meadow);
        let continuing = self.surface.is_some();
        let ground = if let Some(cell) = self.surface {
            cell
        } else {
            let Some(ground) = terrain.surface(point, stats) else {
                return if stats.probe_reads >= 4096 {
                    Site::Wait
                } else {
                    Site::Reject
                };
            };
            self.surface = Some(ground);
            ground
        };
        let feet = ground.as_vec3() + Vec3::new(0.5, 1. + Sweep::SKIN, 0.5);
        let Some(bank) = self.survey(terrain, ground, forest, stats) else {
            return Site::Wait;
        };
        // A multi-tick survey is provisional. A roof, new water or a removed canopy can
        // invalidate earlier evidence even if the final supporting block is unchanged.
        if continuing && terrain.surface(point, stats) != Some(ground) {
            if stats.probe_reads >= 4096 {
                // The previous budget may have ended just after a water sample.
                self.cursor = 0;
                return Site::Wait;
            }
            return Site::Reject;
        }
        // Edited chunks can contain thick constructed roofs, including after a reload
        // resets their live revision. Reserve the entire extra depth on this one line.
        let Some(&owner) = map.get(&ChunkPos::from_world(ground).0) else {
            return Site::Wait;
        };
        let edited = terrain.edited.contains(owner)
            || terrain.revisions.get(owner).is_ok_and(|rev| rev.0 != 0);
        let depth = if edited { 8 } else { 3 };
        if stats.probe_reads + 33 + depth > 4096 {
            self.cursor = 0;
            return Site::Wait;
        }
        if let Some((cell, expected)) = self.woodland {
            stats.probe_reads += 1;
            let Some(actual) = view.block(cell) else {
                return Site::Wait;
            };
            if actual != expected && !bank {
                return Site::Reject;
            }
        }
        // Charge a conservative bound for the support, fluid and body queries at a cell center.
        stats.probe_reads += 32;
        let Some(id) = view.block(ground) else {
            return Site::Wait;
        };
        // Only the installed state can account for both exposed veins and player edits.
        if !terrain.generator.0.is_natural_ground(id)
            || !registry.state(id).collision.contains(&Aabb::FULL)
        {
            return Site::Reject;
        }
        // Ground material alone is ambiguous on a constructed roof. Inspect the same
        // loaded vertical line down to a short soil/rock foundation without worldgen.
        for offset in 1..=depth {
            stats.probe_reads += 1;
            let Some(below) = view.block(ground - IVec3::Y * offset as i32)
            else {
                return Site::Wait;
            };
            if !registry.state(below).collision.contains(&Aabb::FULL) {
                return Site::Reject;
            }
        }
        let kind =
            if bank && !terrain.foods.diet(AnimalKind::Reedheron).is_empty() {
                AnimalKind::Reedheron
            } else if forest && self.woodland.is_some() {
                AnimalKind::Hazelcurl
            } else if grassland && registry.block_of(id).name == roles.grass {
                AnimalKind::Sailbuck
            } else {
                return Site::Reject;
            };
        let body = Animal::bounds_at(kind, feet);
        if !Animal::fits_world(kind, feet)
            || terrain.foods.diet(kind).is_empty()
            || VoxelCollider::new(&view).separation(body) != Some(Vec3::ZERO)
            || view.fluid_contact(body).wet
        {
            return Site::Reject;
        }
        Site::Spawn(kind, feet)
    }
}

impl AnimalTerrain<'_, '_> {
    /// Descend from open sky, skipping uniform air slices and allowing only natural canopy above.
    fn surface(&self, p: IVec2, stats: &mut WildlifeStats) -> Option<IVec3> {
        let view = self.reader.view();
        let registry = self.reader.registry();
        let roles = &self.generator.config().blocks;
        for layer in (ChunkPos::MIN_Y..ChunkPos::MAX_Y).rev() {
            if stats.probe_reads >= 4096 {
                return None;
            }
            let low = IVec3::new(p.x, layer * Chunk::SIZE, p.y);
            let (chunk, _) = ChunkPos::from_world(low);
            let data = view.chunk(chunk)?;
            stats.probe_reads += 1;
            if data.0.uniform() == Some(BlockId::AIR) {
                continue;
            }
            for y in (0..Chunk::SIZE).rev() {
                if stats.probe_reads >= 4096 {
                    return None;
                }
                let cell = low + IVec3::Y * y;
                let id = data.0.get(ChunkPos::from_world(cell).1);
                stats.probe_reads += 1;
                if id == BlockId::AIR {
                    continue;
                }
                let state = registry.state(id);
                if state.fluid.is_some() {
                    return None;
                }
                if state.collision.is_empty() {
                    continue;
                }
                let name = &registry.block_of(id).name;
                if roles.woodland.values().any(|tree| &tree.leaves == name) {
                    continue;
                }
                return Some(cell);
            }
        }
        None
    }
}

/// Compare true feet distances for both admission and hibernation hysteresis.
pub(super) fn nearest(position: Vec3, visitors: &[AnimalVisitor]) -> f32 {
    visitors
        .iter()
        .map(|v| v.position.distance_squared(position))
        .fold(f32::INFINITY, f32::min)
}
