//! Final column geometry, ground cover and tree roots shared by vertical chunks.
use crate::{
    Biome, TerrainGenerator,
    hydrology::Landform,
    meadow::{Footprint, HabitatTile, LooseTile, Meadow},
    trees::{Canopy, Tree},
};
use voxel_block::BlockId;
use voxel_chunk::Chunk;

/// One finished column; soil and surface IDs are resolved once per horizontal tile.
#[derive(Clone, Copy, Default)]
pub(crate) struct Column {
    pub land: Landform,
    pub top: BlockId,
    pub soil: BlockId,
}

/// Compact extrema enable uniform air, water and layered shortcuts.
#[derive(Clone, Copy)]
pub(crate) struct Limits {
    pub ground_max: i32,
    pub water_min: i32,
    pub water_max: i32,
}

/// A 32x32 horizontal footprint, shared by all vertical generation jobs.
#[derive(typed_builder::TypedBuilder)]
pub(crate) struct TerrainTile {
    pub columns: Box<[Column; 1024]>,
    pub canopy: Canopy,
    pub meadow: Meadow,
    pub limits: Limits,
}

impl TerrainTile {
    /// Samples the local terrain and caches every root that can reach this tile.
    pub(crate) fn new(
        g: &TerrainGenerator,
        x0: i32,
        z0: i32,
        mut sample: impl FnMut(i32, i32) -> Landform,
    ) -> Self {
        let mut trees = Vec::new();
        let mut meadow = Meadow::default();
        let mut eligible = Footprint::default();
        let mut limits = Limits {
            ground_max: i32::MIN,
            water_min: i32::MAX,
            water_max: i32::MIN,
        };
        let columns = Box::new(std::array::from_fn(|i| {
            let x = x0 + (i % 32) as i32;
            let z = z0 + (i / 32) as i32;
            let land = sample(x, z);
            let level = land.water.map_or(i32::MIN, |(_, level)| level);
            limits.water_min = limits.water_min.min(level);
            limits.water_max = limits.water_max.max(level);
            limits.ground_max = limits.ground_max.max(land.height);
            let climate = g.vegetation(x, z);
            let (top, soil, grass) = g.ground_cover(x, z, land, climate.0);
            if grass {
                if let Some(tree) =
                    Tree::at(g, x, z, Some(climate), |_| Some(land.height))
                {
                    trees.push(tree);
                } else {
                    eligible.insert(i);
                }
            }
            Column { land, top, soil }
        }));
        if g.config.tree_chance > 0. {
            g.add_border_roots(x0, z0, &mut trees);
        }
        if let Some(roles) = &g.ids.habitats
            && g.ids.grass != BlockId::AIR
            && !eligible.is_empty()
        {
            let habitat = HabitatTile::builder()
                .g(g)
                .roles(roles)
                .columns(&columns)
                .origin(glam::IVec2::new(x0, z0))
                .build();
            habitat.populate(eligible, &trees, &mut meadow);
        }
        if let Some(blocks) = &g.ids.loose {
            // Stones make way for flowers and reeds but lie over grass and ferns.
            let keep = g.ids.habitats.map(|h| [h.flower, h.reed]);
            LooseTile::builder()
                .g(g)
                .blocks(blocks)
                .columns(&columns)
                .origin(glam::IVec2::new(x0, z0))
                .build()
                .populate(keep.as_ref().map_or(&[], |k| k), &mut meadow);
        }
        meadow.exclude_surface_caves(g, x0, z0);
        Self::builder()
            .columns(columns)
            .canopy(Canopy::from(trees))
            .meadow(meadow)
            .limits(limits)
            .build()
    }

    /// Looks up a column using the low bits of signed world coordinates.
    pub(crate) fn at(&self, x: i32, z: i32) -> &Column {
        let index = ((x.cast_unsigned() & 31) | ((z.cast_unsigned() & 31) << 5))
            as usize;
        self.columns
            .get(index)
            .expect("two five-bit coordinates address the tile")
    }
}

impl TerrainGenerator {
    /// Adds only the two-block strips and corner squares from which neighboring crowns can reach.
    fn add_border_roots(&self, x0: i32, z0: i32, trees: &mut Vec<Tree>) {
        let axis = |offset| match offset {
            -1 => -Tree::CROWN..0,
            0 => 0..Chunk::SIZE,
            _ => Chunk::SIZE..Chunk::SIZE + Tree::CROWN,
        };
        let owned = trees.len();
        for dz in -1..=1 {
            for dx in -1..=1 {
                if (dx, dz) == (0, 0) {
                    // Preserve tile placement order even when a custom pack maps trunks to air.
                    trees.rotate_left(owned);
                    continue;
                }
                for z in axis(dz).filter_map(|offset| z0.checked_add(offset)) {
                    for x in
                        axis(dx).filter_map(|offset| x0.checked_add(offset))
                    {
                        let tree = Tree::at(self, x, z, None, |biome| {
                            let land = self.landform(x, z);
                            self.ground_cover(x, z, land, biome)
                                .2
                                .then_some(land.height)
                        });
                        trees.extend(tree);
                    }
                }
            }
        }
    }

    /// Chooses cover, soil and root eligibility from the local water surface.
    fn ground_cover(
        &self,
        x: i32,
        z: i32,
        land: Landform,
        biome: Biome,
    ) -> (BlockId, BlockId, bool) {
        let ids = &self.ids;
        let exposed_water = land.water.filter(|_| land.cave.is_none());
        if biome == Biome::Desert {
            return if self.above_snow_line(x, z, land.height)
                && exposed_water.is_none()
            {
                (ids.snow, ids.sand, false)
            } else {
                (ids.sand, ids.sand, false)
            };
        }
        if let Some((_, level)) = exposed_water {
            let depth = level.saturating_sub(land.height);
            let material =
                ids.sea
                    .and_then(|sea| sea.gravel)
                    .map_or(ids.dirt, |gravel| {
                        let patch = self.noise.sediment(x, z);
                        if patch > -0.25 && depth as f32 <= 3.5 + 3. * patch {
                            ids.sand
                        } else if depth >= 4 && patch < 0.2 {
                            gravel
                        } else {
                            ids.dirt
                        }
                    });
            return (material, material, false);
        }
        if self.above_snow_line(x, z, land.height) {
            return (ids.snow, ids.dirt, false);
        }
        if land.shore
            && ids.sea.is_some_and(|sea| sea.gravel.is_some())
            && self.noise.sediment(x, z) > 0.
        {
            return (ids.sand, ids.sand, false);
        }
        match biome {
            Biome::Snowy => (ids.snowy_grass, ids.dirt, false),
            _ => (ids.grass, ids.dirt, true),
        }
    }
}
