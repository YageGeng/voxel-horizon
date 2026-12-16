//! On-demand regional simulation. Construction dependencies are strictly tile → region → fields.
mod climate;
mod column;
mod ecology;
mod erosion;
// Pure coordinate hashing is shared with the external wildlife sampler.
pub(crate) mod field;
mod groundcover;
pub(crate) mod horizon;
mod landform;
mod palette;
mod profile;
// Sites are resolved inside the owning region, before vertical slicing.
// The public survey result lives beside the placement algorithm.
pub(crate) mod ruins;
mod surface;
mod trees;
mod weather;

use crate::{TerrainCacheStats, WorldgenConfig, WorldgenError, cache::Cache};
use column::Tile;
use erosion::Region;
use glam::I64Vec2;
use palette::Palette;
use std::sync::Arc;
use surface::Surface;
use typed_builder::TypedBuilder;
use voxel_block::BlockRegistry;
use voxel_chunk::BiomeTile;
use voxel_chunk::{Chunk, ChunkPos};

// The erosion border must cover off-tile roots, their climate anchors and
// the terrain sampling stencil. Keep these shared budgets below the layers
// that consume them so the regional solver never depends on a growth model.
const TREE_REACH: i32 = 36;
const TREE_HEADROOM: i32 = 96;
const SITE_SPACING: i64 = 8;
// A site can just touch a tile and still inspect roots at its far edge.
// The longhouse reaches five cells. A 54-cell halo still fits the same five
// erosion rings, preserving the sampled surface outside all ruin footprints.
const RUIN_RADIUS: i64 = 5;
const ROOT_MARGIN: i64 = TREE_REACH as i64 + SITE_SPACING;
const PROBE_REACH: usize = (2 * RUIN_RADIUS + ROOT_MARGIN) as usize;

#[derive(TypedBuilder)]
pub(crate) struct Terrain {
    pub(crate) config: WorldgenConfig,
    palette: Palette,
    pub(crate) connecting: Vec<voxel_block::BlockId>,
    #[builder(default, setter(skip))]
    regions: Cache<Region, 96>,
    #[builder(default, setter(skip))]
    tiles: Cache<Tile, 1024>,
}

impl Terrain {
    /// Validate a pack without starting a map simulation or touching the filesystem.
    pub(crate) fn new(
        config: WorldgenConfig,
        registry: &BlockRegistry,
    ) -> Result<Self, WorldgenError> {
        config.validate_frequencies()?;
        if !(0..=Chunk::SIZE).contains(&config.dirt_depth)
            || !(0.0..=1.0).contains(&config.tree_chance)
            || !(0.0..=1.0).contains(&config.cave_threshold)
            || config.ores.iter().any(|o| !(0.0..=1.0).contains(&o.chance))
        {
            return Err(WorldgenError::InvalidSettings {
                details:
                    "invalid regional soil depth, tree chance, ore chance or cave threshold"
                        .into(),
            });
        }
        let palette = Palette::try_from((&config, registry))?;
        // Inspect only roles used for generation. An unrelated fence in the registry is immaterial.
        let connecting = palette.connecting(registry);
        Ok(Self::builder()
            .connecting(connecting)
            .palette(palette)
            .config(config)
            .build())
    }

    /// An individual point lookup builds only its owner if no tile was published yet.
    pub(crate) fn surface(&self, x: i32, z: i32) -> Surface {
        if let Some(tile) = self
            .tiles
            .ready((x.div_euclid(Chunk::SIZE), z.div_euclid(Chunk::SIZE)))
        {
            return tile.at(x, z);
        }
        let key = Region::key(x, z);
        self.regions
            .get(key, || Region::build(&self.config, key))
            .surface(&self.config, I64Vec2::new(x.into(), z.into()))
    }

    /// Expose occupancy and build counts for real workload verification.
    pub(crate) fn stats(&self) -> TerrainCacheStats {
        self.regions.stats()
    }

    /// Read through the worker cache without pinning heavy terrain buffers in the live world.
    pub(crate) fn resident_tile(
        &self,
        key: (i32, i32),
    ) -> Option<Arc<BiomeTile>> {
        self.tiles.ready(key).map(|tile| Arc::clone(&tile.biomes))
    }

    /// Retain only the small classification array when the heavy tile is evicted.
    pub(crate) fn biome_tile(&self, pos: ChunkPos) -> Arc<BiomeTile> {
        Arc::clone(&self.tile(pos).biomes)
    }

    /// Reuse the same terrain solve for generation and restoring edited columns.
    fn tile(&self, pos: ChunkPos) -> Arc<Tile> {
        let origin = pos.origin();
        self.tiles.get((pos.0.x, pos.0.z), || {
            let key = Region::key(origin.x, origin.z);
            let region =
                self.regions.get(key, || Region::build(&self.config, key));
            Tile::build(
                &self.config,
                &region,
                &self.palette,
                I64Vec2::new(origin.x.into(), origin.z.into()),
            )
        })
    }

    /// Every slice of one stack shares one computation of its surface and tree roots.
    pub(crate) fn generate(&self, pos: ChunkPos) -> Chunk {
        self.tile(pos).slice(
            pos.origin().y,
            &self.palette,
            self.config.dirt_depth,
        )
    }
}
