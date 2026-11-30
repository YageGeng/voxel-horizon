//! Column materials for biomes, beaches and submerged beds.

use voxel_block::BlockId;
use voxel_chunk::Chunk;

use crate::{Biome, TerrainGenerator};

/// Height and soil profile shared by all cells in a chunk column.
#[derive(Clone, Copy, Default)]
pub(super) struct Column {
    pub(super) height: i32,
    pub(super) top: BlockId,
    pub(super) soil: BlockId,
}

/// Ground materials and the vegetation supported by their terrain role.
#[derive(Clone, Copy, Default)]
pub(super) struct SurfaceLayers {
    pub(super) top: BlockId,
    pub(super) soil: BlockId,
    pub(super) supports_trees: bool,
}

impl From<BlockId> for SurfaceLayers {
    /// A uniform deposit uses the same material throughout and has no grassy root bed.
    fn from(material: BlockId) -> Self {
        Self {
            top: material,
            soil: material,
            supports_trees: false,
        }
    }
}

impl TerrainGenerator {
    /// Resolves materials once, and skips biome and sediment noise outside the soil layers.
    pub(super) fn column(&self, x: i32, z: i32, bottom: i32) -> Column {
        let height = self.surface_height(x, z);
        let soil_bottom = height.saturating_sub(self.config.dirt_depth.max(0));
        let layers = if height >= bottom && soil_bottom < bottom + Chunk::SIZE {
            self.surface_layers(x, z, height, self.biome(x, z))
        } else {
            self.ids.stone.into()
        };
        // Only material IDs are needed by the voxel loop; tree eligibility is sampled at candidate roots.
        Column {
            height,
            top: layers.top,
            soil: layers.soil,
        }
    }

    /// Selects ground cover, soil and tree eligibility together for a potential surface.
    pub(super) fn surface_layers(
        &self,
        x: i32,
        z: i32,
        height: i32,
        biome: Biome,
    ) -> SurfaceLayers {
        let ids = &self.ids;
        let mut layers = match biome {
            Biome::Plains => SurfaceLayers {
                top: ids.grass,
                soil: ids.dirt,
                supports_trees: true,
            },
            Biome::Snowy => SurfaceLayers {
                top: ids.snowy_grass,
                soil: ids.dirt,
                supports_trees: false,
            },
            Biome::Desert => ids.sand.into(),
        };
        if height >= self.config.snow_line {
            layers.top = ids.snow;
            layers.supports_trees = false;
        } else if biome != Biome::Desert
            && let Some(material) = self.shore_material(x, z, height)
        {
            layers = material.into();
        }
        layers
    }

    /// Returns the deposit covering this column, or none where dry grass can grow.
    fn shore_material(&self, x: i32, z: i32, height: i32) -> Option<BlockId> {
        let sea = self.ids.sea?;
        let depth = sea.level.saturating_sub(height);
        if depth < -1 {
            return None;
        }
        let Some(gravel) = sea.gravel else {
            return (depth > 0).then_some(self.ids.dirt);
        };
        let patch = self.noise.sediment(x, z);
        if depth <= 0 {
            // The water check keeps inland flats at sea level grassy. World-space
            // probes also see water across the edge of an unloaded neighbor chunk.
            let near_water = patch > 0.0
                && [(4, 0), (-4, 0), (0, 4), (0, -4)].into_iter().any(
                    |(dx, dz)| {
                        self.surface_height(
                            x.saturating_add(dx),
                            z.saturating_add(dz),
                        ) < sea.level
                    },
                );
            return near_water.then_some(self.ids.sand);
        }
        // Vary the lower edge of shallow sand with the same patch used on shore.
        let material = if patch > -0.25 && depth as f32 <= 3.5 + 3.0 * patch {
            self.ids.sand
        } else if depth >= 4 && patch < 0.2 {
            gravel
        } else {
            self.ids.dirt
        };
        Some(material)
    }
}
