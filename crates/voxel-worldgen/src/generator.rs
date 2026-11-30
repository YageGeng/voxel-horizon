//! The chunk generator.

use std::sync::Arc;

use glam::IVec3;
use voxel_block::BlockId;
use voxel_chunk::{Chunk, ChunkPos, LocalPos};

use crate::caves::CaveField;
use crate::noise::TerrainNoise;
use crate::trees::TreePlacer;
use crate::{WorldgenConfig, WorldgenIds};

/// Surface type of a column.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Biome {
    /// Grass and trees.
    #[default]
    Plains,
    /// Sand.
    Desert,
    /// Snow-covered grass.
    Snowy,
}

/// Surface height and biome of one column.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Column {
    pub(crate) height: i32,
    pub(crate) biome: Biome,
}

/// Deterministic terrain generator; `generate` is a pure function of the
/// seed and the chunk position.
pub struct TerrainGenerator {
    pub(crate) config: Arc<WorldgenConfig>,
    pub(crate) ids: WorldgenIds,
    pub(crate) noise: TerrainNoise,
}

impl TerrainGenerator {
    /// Base height where mountain ridges start to add height.
    const MOUNTAIN_BASE: f32 = 60.0;

    /// Height below which no surface lies.
    const MIN_SURFACE: f32 = -120.0;

    /// Height above which no terrain exists, keeping trees inside the world.
    const MAX_SURFACE: f32 = 249.0;

    /// Creates a generator for one world.
    #[must_use]
    pub fn new(config: Arc<WorldgenConfig>, mut ids: WorldgenIds) -> Self {
        let noise = TerrainNoise::new(&config);
        // Terrain roles can share block IDs. Prepare one searchable palette for all workers.
        ids.connecting.sort_unstable();
        ids.connecting.dedup();
        Self { config, ids, noise }
    }

    /// Surface block height of column (`x`, `z`).
    #[must_use]
    pub fn surface_height(&self, x: i32, z: i32) -> i32 {
        let (fx, fz) = (x as f32, z as f32);
        let mut h = self.config.spline_height(self.noise.continent(fx, fz));
        if h > TerrainGenerator::MOUNTAIN_BASE {
            h += self.noise.mountain(fx, fz)
                * (h - TerrainGenerator::MOUNTAIN_BASE)
                * 0.8;
        }
        h += self.noise.detail(fx, fz) * 6.0;
        h.clamp(TerrainGenerator::MIN_SURFACE, TerrainGenerator::MAX_SURFACE)
            .round() as i32
    }

    /// Biome of column (`x`, `z`).
    #[must_use]
    pub fn biome(&self, x: i32, z: i32) -> Biome {
        let (fx, fz) = (x as f32, z as f32);
        let t = self.noise.temperature(fx, fz);
        let m = self.noise.humidity(fx, fz);
        if t < -0.3 {
            Biome::Snowy
        } else if t > 0.35 && m < 0.0 {
            Biome::Desert
        } else {
            Biome::Plains
        }
    }

    /// Height and biome of a column.
    pub(crate) fn column(&self, x: i32, z: i32) -> Column {
        Column {
            height: self.surface_height(x, z),
            biome: self.biome(x, z),
        }
    }

    /// Generates every block of chunk `pos`.
    #[must_use]
    pub fn generate(&self, pos: ChunkPos) -> Chunk {
        if !pos.in_world() {
            return Chunk::Uniform(BlockId::AIR);
        }
        let origin = pos.origin();
        // One noise evaluation per column, reused for all 32 cells.
        let columns: [Column; 1024] = std::array::from_fn(|i| {
            let (dx, dz) = ((i % 32) as i32, (i / 32) as i32);
            self.column(origin.x + dx, origin.z + dz)
        });
        let top = columns.iter().map(|c| c.height).max().unwrap_or(0);
        let mut chunk = if origin.y > top {
            Chunk::Uniform(BlockId::AIR)
        } else {
            self.fill_terrain(origin, &columns)
        };
        // Trees may reach into chunks above the terrain, so they are
        // placed even into all-air chunks.
        TreePlacer { generator: self }.place_into(pos, &mut chunk);
        chunk
    }

    /// Generates a chunk and collects only the cells whose state needs loaded neighbors.
    #[must_use]
    pub fn generate_with_connections(
        &self,
        pos: ChunkPos,
    ) -> (Chunk, Vec<LocalPos>) {
        let chunk = self.generate(pos);
        // Read the final terrain after trees have replaced any underlying states.
        // The built-in palette skips all candidate work.
        let connecting = &self.ids.connecting;
        if connecting.is_empty() {
            return (chunk, Vec::new());
        }
        let cells = match &chunk {
            Chunk::Uniform(id) if connecting.binary_search(id).is_ok() => {
                let mut all = Vec::with_capacity(Chunk::VOLUME);
                all.extend((0..Chunk::VOLUME).filter_map(LocalPos::from_index));
                all
            }
            Chunk::Uniform(_) => Vec::new(),
            Chunk::Dense(states) => states
                .iter()
                .enumerate()
                .filter(|(_, id)| connecting.binary_search(id).is_ok())
                .filter_map(|(index, _)| LocalPos::from_index(index))
                .collect(),
        };
        (chunk, cells)
    }

    /// Soil profile, caves and ores of the chunk at world `origin`.
    fn fill_terrain(&self, origin: IVec3, columns: &[Column; 1024]) -> Chunk {
        let config = &self.config;
        let top = columns.iter().map(|c| c.height).max().unwrap_or(0);
        // Caves are only sampled when some cell lies deep enough.
        let caves = (origin.y < top - config.cave_min_depth)
            .then(|| CaveField::sample(&self.noise, origin));
        Chunk::from_fn(|p| {
            let l = p.as_ivec3();
            let index = usize::try_from(l.x + l.z * Chunk::SIZE).unwrap_or(0);
            let column = columns.get(index).copied().unwrap_or_default();
            let y = origin.y + l.y;
            let block = self.layer_block(column, y);
            let deep = y < column.height - config.cave_min_depth;
            if deep
                && caves
                    .as_ref()
                    .is_some_and(|c| c.is_cave(l, config.cave_threshold))
            {
                return BlockId::AIR;
            }
            if block == self.ids.stone {
                return self.ore_at(origin + l).unwrap_or(block);
            }
            block
        })
    }

    /// Block of the soil profile at world height `y` in `column`.
    pub(crate) fn layer_block(&self, column: Column, y: i32) -> BlockId {
        let ids = &self.ids;
        let h = column.height;
        if y > h {
            BlockId::AIR
        } else if y == h {
            match column.biome {
                _ if h >= self.config.snow_line => ids.snow,
                Biome::Plains => ids.grass,
                Biome::Desert => ids.sand,
                Biome::Snowy => ids.snowy_grass,
            }
        } else if y > h - self.config.dirt_depth - 1 {
            if column.biome == Biome::Desert {
                ids.sand
            } else {
                ids.dirt
            }
        } else {
            ids.stone
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, HashMap, HashSet};
    use std::sync::Arc;

    use glam::IVec3;
    use voxel_block::{
        BlockDataFile, BlockId, BlockRegistry, BlockStateFile, FromJson,
        ModelFile, RegistryBuilder, ResourceLocation, TextureRef, TextureTable,
    };
    use voxel_chunk::ChunkPos;

    use super::*;
    use crate::{WorldgenConfig, WorldgenError, WorldgenIds};

    const CONFIG: &str = include_str!(
        "../../../assets/content/data/horizon/worldgen/settings.json"
    );

    const NAMES: &[&str] = &[
        "coal_ore",
        "dirt",
        "fence",
        "grass",
        "iron_ore",
        "leaves",
        "log",
        "rail",
        "sand",
        "snow",
        "snowy_grass",
        "stone",
    ];

    /// A registry of opaque cubes and an optional connecting terrain block.
    fn registry() -> BlockRegistry {
        let id = |s: &str| s.parse::<ResourceLocation>().unwrap();
        let states: BTreeMap<_, _> = NAMES
            .iter()
            .map(|n| {
                let src = r#"{"variants":{"":{"model":"block/cube"}}}"#;
                (id(n), BlockStateFile::from_json(src).unwrap())
            })
            .collect();
        let data: BTreeMap<_, _> = NAMES
            .iter()
            .map(|n| {
                let src = if matches!(*n, "fence" | "rail") {
                    include_str!(
                        "../../../assets/content/data/horizon/block/fence.json"
                    )
                } else {
                    r#"{"solid":true,"render_layer":"opaque"}"#
                };
                (id(n), BlockDataFile::from_json(src).unwrap())
            })
            .collect();
        let cube = r#"{"elements":[{"from":[0,0,0],"to":[16,16,16],
            "faces":{"up":{"texture":"block/t","cullface":"up"}}}]}"#;
        let models = HashMap::from([(
            id("block/cube"),
            ModelFile::from_json(cube).unwrap(),
        )]);
        let textures = TextureTable(HashMap::from([(
            id("block/t"),
            TextureRef::default(),
        )]));
        RegistryBuilder::builder()
            .states(&states)
            .data(&data)
            .models(&models)
            .textures(&textures)
            .tags(&BTreeMap::from([(
                id("fence_connectable"),
                voxel_block::TagFile::from_json(r#"{"values":["fence"]}"#)
                    .unwrap(),
            )]))
            .build()
            .build()
            .unwrap()
    }

    fn generator_with_seed(seed: i32) -> (TerrainGenerator, BlockRegistry) {
        let mut config: WorldgenConfig =
            WorldgenConfig::from_json(CONFIG).unwrap();
        config.seed = seed;
        let r = registry();
        let ids =
            WorldgenIds::resolve(&config.blocks, &config.ores, &r).unwrap();
        (TerrainGenerator::new(Arc::new(config), ids), r)
    }

    fn block_at(g: &TerrainGenerator, cell: IVec3) -> BlockId {
        let (pos, local) = ChunkPos::from_world(cell);
        g.generate(pos).get(local)
    }

    fn name_of(r: &BlockRegistry, id: BlockId) -> &str {
        r.block_of(id).name.path()
    }

    #[test]
    fn same_seed_same_chunk() {
        let (g, _) = generator_with_seed(1);
        let p = ChunkPos(IVec3::new(0, 1, 0));
        assert_eq!(g.generate(p), g.generate(p));
    }

    /// A connecting surface contributes only its actual positions, even when other
    /// non-uniform chunks were generated with the very same palette.
    #[test]
    fn connection_candidates_follow_the_finished_chunk() {
        let registry = registry();
        let mut config = WorldgenConfig::from_json(CONFIG).unwrap();
        config.blocks.snow = "fence".parse().unwrap();
        config.snow_line = i32::MIN;
        config.detail_frequency = 0.;
        config.height_spline = vec![[-1., 42.], [1., 42.]];
        // Both soil and rock reach the lower chunk, independent of ore placement.
        config.dirt_depth = 16;
        config.cave_min_depth = 64;
        config.ores.clear();
        let ids = WorldgenIds::resolve(&config.blocks, &config.ores, &registry)
            .unwrap();
        let fence = ids.snow;
        let generator = TerrainGenerator::new(Arc::new(config), ids);
        let surface = ChunkPos(IVec3::Y);
        let (chunk, candidates) = generator.generate_with_connections(surface);
        let expected: HashSet<_> = (0..32)
            .flat_map(|x| (0..32).map(move |z| IVec3::new(x, 10, z)))
            .collect();
        assert_eq!(candidates.len(), expected.len());
        assert_eq!(
            candidates
                .iter()
                .map(|p| p.as_ivec3())
                .collect::<HashSet<_>>(),
            expected
        );
        assert!(candidates.iter().all(|local| chunk.get(*local) == fence));
        let (underground, empty) =
            generator.generate_with_connections(ChunkPos(IVec3::ZERO));
        assert!(
            underground.uniform().is_none(),
            "ordinary soil and rock occupy the lower chunk"
        );
        assert!(empty.is_empty());
    }

    /// A uniform connecting layer enumerates the entire chunk even when configured
    /// connecting block IDs are resolved in the reverse of registry order.
    #[test]
    fn uniform_connecting_rock_yields_every_cell() {
        let registry = registry();
        let mut config = WorldgenConfig::from_json(CONFIG).unwrap();
        config.blocks.grass = "rail".parse().unwrap();
        config.blocks.dirt = "fence".parse().unwrap();
        config.blocks.stone = "rail".parse().unwrap();
        config.detail_frequency = 0.;
        config.height_spline = vec![[-1., 42.], [1., 42.]];
        config.cave_min_depth = 64;
        config.ores.clear();
        let ids = WorldgenIds::resolve(&config.blocks, &config.ores, &registry)
            .unwrap();
        let rail = ids.stone;
        let generator = TerrainGenerator::new(Arc::new(config), ids);
        let (rock, cells) =
            generator.generate_with_connections(ChunkPos(IVec3::ZERO));
        assert_eq!(rock.uniform(), Some(rail));
        assert_eq!(cells.len(), Chunk::VOLUME);
        assert_eq!(
            cells.into_iter().collect::<HashSet<_>>().len(),
            Chunk::VOLUME
        );

        let (sky, cells) =
            generator.generate_with_connections(ChunkPos(IVec3::Y * 7));
        assert_eq!(sky.uniform(), Some(BlockId::AIR));
        assert!(cells.is_empty());
    }

    #[test]
    fn different_seed_differs() {
        let (a, _) = generator_with_seed(1);
        let (b, _) = generator_with_seed(2);
        let differs = (0..64).any(|i| {
            a.surface_height(i * 7, i * 3) != b.surface_height(i * 7, i * 3)
        });
        assert!(differs);
    }

    #[test]
    fn column_layers_follow_surface() {
        let (g, r) = generator_with_seed(7);
        let config: WorldgenConfig = WorldgenConfig::from_json(CONFIG).unwrap();
        for (x, z) in [(10, 10), (-200, 37), (513, -1024)] {
            let h = g.surface_height(x, z);
            let top = name_of(&r, block_at(&g, IVec3::new(x, h, z))).to_owned();
            assert!(
                ["grass", "sand", "snowy_grass", "snow"]
                    .contains(&top.as_str()),
                "{top}"
            );
            assert_eq!(block_at(&g, IVec3::new(x, h + 1, z)), BlockId::AIR);
            let deep = IVec3::new(x, h - config.dirt_depth - 1, z);
            assert_eq!(name_of(&r, block_at(&g, deep)), "stone");
        }
    }

    #[test]
    fn snow_line_forces_snow() {
        let (g, r) = generator_with_seed(7);
        let (x, z) = (-4000..4000)
            .step_by(16)
            .flat_map(|x| (-4000..4000).step_by(16).map(move |z| (x, z)))
            .find(|(x, z)| g.surface_height(*x, *z) >= 140)
            .expect("seed 7 has mountains above the snow line");
        let h = g.surface_height(x, z);
        assert_eq!(name_of(&r, block_at(&g, IVec3::new(x, h, z))), "snow");
    }

    #[test]
    fn heights_stay_inside_world() {
        let (g, _) = generator_with_seed(3);
        for i in -50..50 {
            let h = g.surface_height(i * 97, i * -61);
            assert!((-120..250).contains(&h), "{h}");
        }
    }

    #[test]
    fn chunk_above_terrain_is_uniform_air() {
        let (g, _) = generator_with_seed(1);
        assert_eq!(
            g.generate(ChunkPos(IVec3::new(0, 7, 0))).uniform(),
            Some(BlockId::AIR)
        );
        assert_eq!(
            g.generate(ChunkPos(IVec3::new(0, 9, 0))).uniform(),
            Some(BlockId::AIR)
        );
    }

    #[test]
    fn unknown_block_name_reports_field() {
        let mut config: WorldgenConfig =
            WorldgenConfig::from_json(CONFIG).unwrap();
        config.blocks.sand = "sandd".parse().unwrap();
        let err =
            WorldgenIds::resolve(&config.blocks, &config.ores, &registry())
                .unwrap_err();
        assert_eq!(
            err,
            WorldgenError::UnknownBlock {
                field: "sand".to_owned(),
                name: "sandd".parse().unwrap()
            }
        );
    }

    /// Unknown blocks are reported with their full id.
    #[test]
    fn unknown_block_reports_full_id() {
        let mut config: WorldgenConfig =
            WorldgenConfig::from_json(CONFIG).unwrap();
        config.blocks.stone = "granite".parse().unwrap();
        let err =
            WorldgenIds::resolve(&config.blocks, &config.ores, &registry())
                .unwrap_err();
        assert!(err.to_string().contains("`horizon:granite`"), "{err}");
    }

    #[test]
    fn unknown_ore_reports_field() {
        let mut config: WorldgenConfig =
            WorldgenConfig::from_json(CONFIG).unwrap();
        config.ores[1].block = "gold_ore".parse().unwrap();
        let err =
            WorldgenIds::resolve(&config.blocks, &config.ores, &registry())
                .unwrap_err();
        assert_eq!(
            err.to_string(),
            "worldgen field `ores[1]`: unknown block `horizon:gold_ore`"
        );
    }

    /// Caves, ores and trees, which need whole chunks around them.
    mod features {
        use std::collections::HashMap;

        use glam::IVec3;
        use voxel_block::BlockId;
        use voxel_chunk::{Chunk, ChunkPos};

        use super::{generator_with_seed, name_of};
        use crate::TerrainGenerator;
        use crate::trees::TreePlacer;

        /// Generates chunks on demand and caches them.
        struct World<'a> {
            g: &'a TerrainGenerator,
            chunks: HashMap<ChunkPos, Chunk>,
        }

        impl World<'_> {
            fn block(&mut self, cell: IVec3) -> BlockId {
                let (pos, local) = ChunkPos::from_world(cell);
                let g = self.g;
                self.chunks
                    .entry(pos)
                    .or_insert_with(|| g.generate(pos))
                    .get(local)
            }
        }

        #[test]
        fn caves_never_breach_top_layers() {
            let (g, _) = generator_with_seed(11);
            let mut w = World {
                g: &g,
                chunks: HashMap::new(),
            };
            for x in (-64..64).step_by(5) {
                for z in (-64..64).step_by(5) {
                    let h = g.surface_height(x, z);
                    for y in h - 3..=h {
                        assert_ne!(
                            w.block(IVec3::new(x, y, z)),
                            BlockId::AIR,
                            "({x},{y},{z}) h={h}"
                        );
                    }
                }
            }
        }

        #[test]
        fn caves_exist_underground() {
            let (g, _) = generator_with_seed(11);
            let air = (-3..0)
                .flat_map(|y| {
                    (-2..2).map(move |x| ChunkPos(IVec3::new(x, y, 0)))
                })
                .map(|p| g.generate(p))
                .any(|c| {
                    c.uniform().is_none() && {
                        let mut found = false;
                        for i in 0..32u32 {
                            let p = voxel_chunk::LocalPos::new(i, i, 31 - i)
                                .unwrap();
                            found |= c.get(p) == BlockId::AIR;
                        }
                        found
                    }
                });
            assert!(air);
        }

        #[test]
        fn trees_match_across_chunk_border() {
            let (g, r) = generator_with_seed(5);
            let placer = TreePlacer { generator: &g };
            // A tree rooted in the last column of a chunk spills east.
            let tree = (-2048..2048)
                .flat_map(|cx| (-64..64).map(move |z| (cx * 32 + 31, z)))
                .find_map(|(x, z)| placer.tree_at(x, z))
                .expect("some tree grows on a chunk's east edge");
            let mut w = World {
                g: &g,
                chunks: HashMap::new(),
            };
            let trunk_top = tree.root + IVec3::Y * tree.trunk;
            assert_eq!(name_of(&r, w.block(tree.root + IVec3::Y)), "log");
            assert_eq!(name_of(&r, w.block(trunk_top)), "log");
            // The canopy cell just across the border, in the east chunk.
            let east = trunk_top + IVec3::new(1, 1, 0);
            assert_eq!(name_of(&r, w.block(east)), "leaves");
        }

        #[test]
        fn trees_grow_only_on_plains_grass() {
            let (g, r) = generator_with_seed(5);
            let placer = TreePlacer { generator: &g };
            let mut w = World {
                g: &g,
                chunks: HashMap::new(),
            };
            let mut seen = 0;
            for x in -256..256 {
                for z in -64..64 {
                    if let Some(tree) = placer.tree_at(x, z) {
                        seen += 1;
                        assert_eq!(name_of(&r, w.block(tree.root)), "grass");
                    }
                }
            }
            assert!(seen > 0);
        }

        #[test]
        fn ores_only_replace_stone_in_range() {
            let (g, r) = generator_with_seed(9);
            let mut iron_too_high = 0;
            let mut ores = 0;
            for cy in -2..2 {
                let pos = ChunkPos(IVec3::new(0, cy, 0));
                let chunk = g.generate(pos);
                for y in 0..32u32 {
                    for z in 0..32u32 {
                        for x in 0..32u32 {
                            let local =
                                voxel_chunk::LocalPos::new(x, y, z).unwrap();
                            let id = chunk.get(local);
                            let name = name_of(&r, id);
                            if name.ends_with("_ore") {
                                ores += 1;
                                let world = pos.origin() + local.as_ivec3();
                                let h = g.surface_height(world.x, world.z);
                                assert!(
                                    world.y < h - 3,
                                    "ore in soil at {world}"
                                );
                                if name == "iron_ore" && world.y > 60 {
                                    iron_too_high += 1;
                                }
                            }
                        }
                    }
                }
            }
            assert!(ores > 0);
            assert_eq!(iron_too_high, 0);
        }

        #[test]
        fn generation_remains_deterministic_with_features() {
            let (g, _) = generator_with_seed(5);
            for x in -3..3 {
                let p = ChunkPos(IVec3::new(x, 1, 0));
                assert_eq!(g.generate(p), g.generate(p));
            }
        }
    }
}
