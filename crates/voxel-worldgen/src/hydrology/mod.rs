//! Stateless raw terrain feeds immutable basin plans, then shared horizontal columns.
mod basin;
mod cache;
mod ocean;
mod valley;

use crate::TerrainGenerator;
use crate::surface::TerrainTile;
use basin::Basin;
use cache::Cache;
use glam::I64Vec2;
use ocean::OceanMap;
use std::sync::Arc;
use valley::Valley;
use voxel_chunk::{Chunk, ChunkPos};

const WORLD_BOTTOM: i32 = ChunkPos::MIN_Y * Chunk::SIZE;
const WORLD_TOP: i32 = ChunkPos::MAX_Y * Chunk::SIZE - 1;

/// The surface water occupying a world column.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WaterBody {
    /// Standing inland water at a basin outlet.
    Lake,
    /// Connected headwaters, tributaries, or trunk channel.
    River,
    /// Open coastal water sharing the configured sea level.
    Ocean,
}

/// Exterior ground and waterline sampled together at the same horizontal coordinates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TerrainSurface {
    /// Height of the exposed ground, including the roof over a river cave.
    pub ground: i32,
    /// Kind and inclusive level of the water, which may lie below the ground.
    pub water: Option<(WaterBody, i32)>,
}

/// Vertical extent of a river passage underneath the intact ground surface.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct RiverCave {
    pub bed: i16,
    pub ceiling: i16,
}

/// Exterior terrain, water level and optional underground passage before vegetation placement.
#[derive(
    Clone, Copy, Default, Debug, PartialEq, Eq, typed_builder::TypedBuilder,
)]
pub(crate) struct Landform {
    pub height: i32,
    #[builder(default)]
    pub water: Option<(WaterBody, i32)>,
    #[builder(default)]
    pub shore: bool,
    #[builder(default)]
    pub cave: Option<RiverCave>,
}

impl Landform {
    /// Creates an unmodified, dry ground column.
    pub(crate) fn dry(height: i32) -> Self {
        Self::builder().height(height).build()
    }
}

/// Resident basin plans and total completed builds for diagnostics.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WatershedCacheStats {
    /// Resident entries, including in-flight construction.
    pub entries: usize,
    /// Largest simultaneous resident count.
    pub peak_entries: usize,
    /// Number of published plans over this generator's lifetime.
    pub builds: u64,
}

/// Per-world caches have independent keys and strictly one-way construction dependencies.
#[derive(typed_builder::TypedBuilder)]
#[builder(field_defaults(default, setter(skip)))]
pub(crate) struct Hydrology {
    oceans: Cache<OceanMap, 32>,
    basins: Cache<Basin, 32>,
    tiles: Cache<TerrainTile, 1024>,
    valleys: Cache<Valley, 1024>,
}

impl Default for Hydrology {
    /// Starts all coordinate caches empty for the new generator.
    fn default() -> Self {
        Self::builder().build()
    }
}

impl TerrainGenerator {
    /// Looks up the bounded plan containing this column; building a basin only samples raw terrain.
    fn basin_at(&self, x: i32, z: i32) -> Arc<Basin> {
        let owner = Basin::owner(self.config.seed, x, z);
        self.hydrology
            .basins
            .get(owner, || Basin::build(self, owner))
    }

    /// Shares one halo-based bank field across all vertical chunks and point queries.
    fn valley_at(&self, cx: i32, cz: i32) -> Arc<Valley> {
        self.hydrology
            .valleys
            .get((cx, cz), || Valley::build(self, cx, cz))
    }

    /// Reports bounded drainage work separately from per-chunk filling.
    #[must_use]
    pub fn watershed_cache_stats(&self) -> WatershedCacheStats {
        self.hydrology.basins.stats()
    }

    /// Gets the immutable ocean shapes that could influence this world column.
    fn ocean_map(&self, x: i32, z: i32) -> Arc<OceanMap> {
        let key = OceanMap::key(x, z);
        self.hydrology
            .oceans
            .get(key, || OceanMap::build(self, key))
    }

    /// Pins the ocean neighborhoods touched by one bounded basin build, avoiding per-bank locks.
    fn raw_sampler(&self) -> impl Fn((i32, i32)) -> Landform + '_ {
        let maps = [const { std::cell::OnceCell::new() }; 9];
        move |(x, z)| {
            let Some(sea) = self.ids.sea else {
                return Landform::dry(self.base_height(x, z));
            };
            let key = OceanMap::key(x, z);
            // A clipped watershed touches at most three consecutive ocean squares per axis.
            let index = key.0.rem_euclid(3) + 3 * key.1.rem_euclid(3);
            let slot = maps
                .get(index.cast_unsigned() as usize)
                .expect("a 3x3 ocean neighborhood");
            let (stored, map) =
                slot.get_or_init(|| (key, self.ocean_map(x, z)));
            if *stored != key {
                return self.raw_landform(x, z);
            }
            map.sculpt(
                I64Vec2::new(x.into(), z.into()),
                self.base_height(x, z),
                sea.level,
            )
        }
    }

    /// Samples only original terrain and ocean masks; basin builds may safely call this.
    pub(crate) fn raw_landform(&self, x: i32, z: i32) -> Landform {
        let base = self.base_height(x, z);
        match self.ids.sea {
            Some(sea) => self.ocean_map(x, z).sculpt(
                I64Vec2::new(x.into(), z.into()),
                base,
                sea.level,
            ),
            None => Landform::dry(base),
        }
    }

    /// Resolves ocean and watershed ownership once for an entire horizontal chunk.
    pub(crate) fn terrain_tile(&self, cx: i32, cz: i32) -> Arc<TerrainTile> {
        self.hydrology.tiles.get((cx, cz), || {
            let x0 = cx * 32;
            let z0 = cz * 32;
            let water = self.ids.sea.map(|sea| {
                let ocean = self.ocean_map(x0, z0);
                (
                    sea.level,
                    ocean,
                    self.basin_at(x0, z0),
                    self.valley_at(cx, cz),
                )
            });

            let area = water
                .as_ref()
                .and_then(|(_, _, basin, _)| basin.tile(x0, z0));
            TerrainTile::new(self, x0, z0, |x, z| {
                let height = self.base_height(x, z);
                let mut land = match &water {
                    Some((level, ocean, _, _)) => ocean.sculpt(
                        I64Vec2::new(x.into(), z.into()),
                        height,
                        *level,
                    ),
                    None => Landform::dry(height),
                };
                let ocean_floor =
                    water.as_ref().filter(|_| land.shore).map(|v| v.0);
                if let Some(tile) = area {
                    tile.apply(x, z, &mut land);
                }
                if let Some((_, _, _, valley)) = &water {
                    valley.sculpt(x, z, &mut land, ocean_floor);
                }
                land
            })
        })
    }

    /// Standalone point queries reuse warm tiles and avoid filling 1024 columns on a cold sample.
    pub(crate) fn landform(&self, x: i32, z: i32) -> Landform {
        if let Some(tile) = self
            .hydrology
            .tiles
            .ready((x.div_euclid(32), z.div_euclid(32)))
        {
            return tile.at(x, z).land;
        }
        let mut land = self.raw_landform(x, z);
        // Ocean beds and waterlines are final before inland channels or banks are applied.
        if land.water.is_some() {
            return land;
        }
        if let Some(sea) = self.ids.sea {
            let floor = land.shore.then_some(sea.level);
            self.basin_at(x, z).apply(x, z, &mut land);
            self.valley_at(x.div_euclid(32), z.div_euclid(32))
                .sculpt(x, z, &mut land, floor);
        }
        land
    }

    /// Samples both exterior ground and the waterline with one column lookup.
    #[must_use]
    pub fn surface_at(&self, x: i32, z: i32) -> TerrainSurface {
        let land = self.landform(x, z);
        TerrainSurface {
            ground: land.height,
            water: land.water,
        }
    }

    /// Returns the exterior ground height, including the mountain surface above a river cave.
    #[must_use]
    pub fn surface_height(&self, x: i32, z: i32) -> i32 {
        self.surface_at(x, z).ground
    }

    /// Returns the occupied water cells in the column, from the first wet block to the waterline.
    #[must_use]
    pub fn water_column(
        &self,
        x: i32,
        z: i32,
    ) -> Option<(WaterBody, std::ops::RangeInclusive<i32>)> {
        let land = self.landform(x, z);
        let (kind, level) = land.water?;
        let bed = land.cave.map_or(land.height, |cave| i32::from(cave.bed));
        Some((kind, bed + 1..=level))
    }

    /// Returns the water type and inclusive water level, including water flowing underground.
    #[must_use]
    pub fn water_at(&self, x: i32, z: i32) -> Option<(WaterBody, i32)> {
        self.surface_at(x, z).water
    }
}

#[cfg(test)]
mod tests {
    use crate as voxel_worldgen;
    // The graph and tile tests generate the same registered terrain as the public integration tests.
    include!("../../tests/worldgen/common.rs");

    /// A cold border crown and its vertical neighbors share just the requested horizontal tile.
    #[test]
    fn border_canopy_does_not_bake_surrounding_terrain_tiles() {
        let (g, registry) = generator_with_seed(5);
        // The source trunk is at (-65505, 57, -58), one column west of this tile.
        let crown = IVec3::new(-65504, 63, -58);
        let (pos, local) = ChunkPos::from_world(crown);
        let chunk = g.generate(pos);
        assert_eq!(name_of(&registry, chunk.get(local)), "leaves");
        assert_eq!(g.hydrology.tiles.stats().builds, 1);
        let tile = g.terrain_tile(pos.0.x, pos.0.z);
        assert!(!tile.canopy.roots(pos.0.y).is_empty());
        assert!(tile.canopy.roots(ChunkPos::MIN_Y).is_empty());
        assert!(tile.canopy.roots(ChunkPos::MAX_Y - 1).is_empty());
        for y in [pos.0.y - 1, pos.0.y + 1] {
            let _ = g.generate(ChunkPos(IVec3::new(pos.0.x, y, pos.0.z)));
        }
        assert_eq!(g.hydrology.tiles.stats().builds, 1);
        // Requesting the trunk's own tile later produces the seeded log and exactly one more build.
        let trunk = IVec3::new(-65505, 58, -58);
        assert_eq!(name_of(&registry, block_at(&g, trunk)), "log");
        assert_eq!(g.hydrology.tiles.stats().builds, 2);
    }
}
