use glam::IVec3;
use std::collections::{BTreeMap, HashMap};
use voxel_block::{
    BlockDataFile, BlockId, BlockRegistry, BlockStateFile, FromJson, ModelFile,
    RegistryBuilder, ResourceLocation, TextureRef, TextureTable,
};
use voxel_chunk::{Chunk, ChunkPos};
use voxel_worldgen::{TerrainGenerator, WorldgenConfig};

pub(super) const CONFIG: &str = include_str!(
    "../../../../assets/content/data/horizon/worldgen/settings.json"
);

/// Seed for the reference terrain, independent of the pack's playable default.
pub(super) const REFERENCE_SEED: i32 = 20_261_128;

pub(super) const NAMES: &[&str] = &[
    "birch_leaves",
    "birch_log",
    "coal_ore",
    "dirt",
    "fallen_branch",
    "fence",
    "fern",
    "flint",
    "grass",
    "gravel",
    "iron_ore",
    "leaves",
    "log",
    "meadow_clover",
    "meadow_tussock",
    "meadow_yarrow",
    "poppy",
    "rail",
    "reed",
    "rock",
    "sand",
    "seed_grass",
    "short_grass",
    "snow",
    "snowy_grass",
    "stone",
    "tall_grass",
    "water",
];

/// Builds the registry for the bundled worldgen settings.
pub(super) fn registry() -> BlockRegistry {
    registry_from_names(NAMES)
}

/// Builds only the supplied terrain blocks, including their connection rules.
pub(super) fn registry_from_names(names: &[&str]) -> BlockRegistry {
    let id = |s: &str| {
        s.parse::<ResourceLocation>()
            .expect("valid fixture block or model name")
    };
    let states: BTreeMap<_, _> = names
        .iter()
        .map(|n| {
            let src = r#"{"variants":{"":{"model":"block/cube"}}}"#;
            (
                id(n),
                BlockStateFile::from_json(src).expect("valid test blockstate"),
            )
        })
        .collect();
    let data: BTreeMap<_, _> = names
        .iter()
        .map(|n| {
            let src = if matches!(*n, "fence" | "rail") {
                include_str!(
                    "../../../../assets/content/data/horizon/block/fence.json"
                )
            } else {
                r#"{"solid":true,"render_layer":"opaque"}"#
            };
            (
                id(n),
                BlockDataFile::from_json(src).expect("valid test block data"),
            )
        })
        .collect();
    let cube = r#"{"elements":[{"from":[0,0,0],"to":[16,16,16],
        "faces":{"up":{"texture":"block/t","cullface":"up"}}}]}"#;
    let models = HashMap::from([(
        id("block/cube"),
        ModelFile::from_json(cube).expect("valid test model"),
    )]);
    let textures =
        TextureTable(HashMap::from([(id("block/t"), TextureRef::default())]));
    RegistryBuilder::builder()
        .states(&states)
        .data(&data)
        .models(&models)
        .textures(&textures)
        .tags(&BTreeMap::from([(
            id("fence_connectable"),
            voxel_block::TagFile::from_json(r#"{"values":["fence"]}"#)
                .expect("valid connection tag"),
        )]))
        .build()
        .build()
        .expect("worldgen fixture registry")
}

/// Loads the terrain rules with the seed selected by the test.
pub(super) fn settings(seed: i32) -> WorldgenConfig {
    let mut config =
        WorldgenConfig::from_json(CONFIG).expect("bundled terrain settings");
    config.seed = seed;
    config
}

/// Creates a generator for the bundled settings with a chosen seed.
pub(super) fn generator_with_seed(
    seed: i32,
) -> (TerrainGenerator, BlockRegistry) {
    let config = settings(seed);
    let r = registry();
    (
        TerrainGenerator::new(config, &r).expect("valid worldgen fixture"),
        r,
    )
}

/// Reads one world-space cell from its generated chunk.
pub(super) fn block_at(g: &TerrainGenerator, cell: IVec3) -> BlockId {
    let (pos, local) = ChunkPos::from_world(cell);
    g.generate(pos).get(local)
}

/// Returns the registered path of the generated state.
pub(super) fn name_of(r: &BlockRegistry, id: BlockId) -> &str {
    r.block_of(id).name.path()
}

/// Generates chunks on demand and caches them.
pub(super) struct World<'a> {
    g: &'a TerrainGenerator,
    chunks: HashMap<ChunkPos, Chunk>,
}

impl<'a> From<&'a TerrainGenerator> for World<'a> {
    /// Starts with an empty cache for this generator.
    fn from(g: &'a TerrainGenerator) -> Self {
        Self {
            g,
            chunks: HashMap::new(),
        }
    }
}

impl World<'_> {
    /// Generates each requested chunk once and reads the world-space cell.
    pub(super) fn block(&mut self, cell: IVec3) -> BlockId {
        let (pos, local) = ChunkPos::from_world(cell);
        let g = self.g;
        self.chunks
            .entry(pos)
            .or_insert_with(|| g.generate(pos))
            .get(local)
    }
}
