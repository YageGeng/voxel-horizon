//! On-demand regional simulation. Construction dependencies are strictly tile → region → fields.
mod climate;
mod column;
mod ecology;
mod erosion;
// Pure coordinate hashing is shared with the external wildlife sampler.
pub(crate) mod field;
// Share one province and layer sampler across terrain consumers.
mod geology;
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
// Replay mineral origins independently of tile ownership and vertical load order.
mod veins;
mod weather;

use crate::{TerrainCacheStats, WorldgenConfig, WorldgenError, cache::Cache};
use column::Tile;
use erosion::Region;
use glam::I64Vec2;
use palette::Palette;
use std::sync::Arc;
use surface::Surface;
use typed_builder::TypedBuilder;
use voxel_block::{BlockId, BlockRegistry};
use voxel_chunk::BiomeTile;
use voxel_chunk::{Chunk, ChunkPos};

// The erosion border must cover off-tile roots, their climate anchors and
// the terrain sampling stencil. Keep these shared budgets below the layers
// that consume them so the regional solver never depends on a growth model.
const TREE_REACH: i32 = 36;
const TREE_HEADROOM: i32 = 96;
const SITE_SPACING: i64 = 8;
// A site can just touch a tile and still inspect roots at its far edge.
const RUIN_RADIUS: i64 = 5;
const ROOT_MARGIN: i64 = TREE_REACH as i64 + SITE_SPACING;
// A clue may come from the far side of a 14-radius vein plus three cells
// of offset. An opposing center needs ground only, without a biome anchor.
const SOURCE_REACH: usize = 2 * 14 + 3;
const PROBE_REACH: usize = SOURCE_REACH + 32;
const _: () = assert!((2 * RUIN_RADIUS + ROOT_MARGIN) as usize <= PROBE_REACH);
const _: () = assert!(SOURCE_REACH + SITE_SPACING as usize <= PROBE_REACH);
const _: () = assert!(PROBE_REACH == 63);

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
        mut config: WorldgenConfig,
        registry: &BlockRegistry,
    ) -> Result<Self, WorldgenError> {
        config.validate_frequencies()?;
        // Workers rely on valid province spacing and positive layer thicknesses.
        if let Some(geology) = &config.geology {
            geology.validate()?;
        }
        // Validate typed overrides before binding any host states.
        config.validate_ores()?;
        if !(0..=Chunk::SIZE).contains(&config.dirt_depth)
            || !(0.0..=1.0).contains(&config.tree_chance)
            || !(0.0..=1.0).contains(&config.cave_threshold)
        {
            return Err(WorldgenError::InvalidSettings {
                details:
                    "invalid regional soil depth, tree chance or cave threshold"
                        .into(),
            });
        }
        let palette = Palette::try_from((&config, registry))?;
        // Sort only after all diagnostics have used the source indices. The
        // handshake still reads the unmodified content pack, not this owned copy.
        for ore in &mut config.ores {
            ore.windows.sort_unstable_by_key(|window| window.key);
        }
        // Inspect only roles used for generation. An unrelated fence in the registry is immaterial.
        let connecting = palette.connecting(registry);
        Ok(Self::builder()
            .connecting(connecting)
            .palette(palette)
            .config(config)
            .build())
    }

    /// Classify an installed habitat block without generating a column or scanning for veins.
    pub(crate) fn is_natural_ground(&self, state: BlockId) -> bool {
        self.palette
            .natural_ground
            .get(usize::from(state.0))
            .copied()
            .unwrap_or(false)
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
