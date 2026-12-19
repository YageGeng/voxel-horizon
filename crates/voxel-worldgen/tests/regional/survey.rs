//! World-scale height and habitat survey across the eight fixed statistics seeds.
use super::pack;
use glam::IVec3;
use std::collections::BTreeMap;
use voxel_assets::ContentRules;
use voxel_block::BlockId;
use voxel_chunk::{Biome, Chunk, ChunkPos};
use voxel_worldgen::{NATURAL_TOP, TerrainGenerator, WorldgenConfig};

/// The same seeds as the `voxel-world` statistics baseline.
const SEEDS: [i32; 8] = [
    i32::MIN,
    -1_980_697_397,
    -1,
    0,
    1,
    20_261_128,
    123_456_789,
    i32::MAX,
];
/// Revision 13 habitat shares summed over all eight seeds, recorded before compression.
const REV13_SHARES: [(Biome, f64); 24] = [
    (Biome::Plains, 0.1206),
    (Biome::Forest, 0.1074),
    (Biome::Desert, 0.0173),
    (Biome::Snowy, 0.0255),
    (Biome::IceCap, 0.0019),
    (Biome::Taiga, 0.0733),
    (Biome::Tundra, 0.0105),
    (Biome::MixedForest, 0.0717),
    (Biome::Meadow, 0.1199),
    (Biome::Rainforest, 0.0073),
    (Biome::Savanna, 0.0445),
    (Biome::Badlands, 0.0068),
    (Biome::RedCanyon, 0.0014),
    (Biome::Swamp, 0.0081),
    (Biome::Wetland, 0.0206),
    (Biome::RiverValley, 0.0736),
    (Biome::Lake, 0.0007),
    (Biome::ShallowOcean, 0.0747),
    (Biome::DeepOcean, 0.0876),
    (Biome::CoralReef, 0.0079),
    (Biome::Beach, 0.0158),
    (Biome::AlpineMeadow, 0.0972),
    (Biome::RockyMountain, 0.0031),
    (Biome::Glacier, 0.0025),
];
/// Half-width of the sampled square, in blocks.
const RADIUS: i32 = 6144;
/// Grid spacing of the sampled square, in blocks.
const STEP: usize = 48;

/// Highest ground height a column may reach while leaving tree headroom below 512.
const CEILING: i32 = NATURAL_TOP - 96;

/// Sorted ground heights of one seed's survey grid.
struct Heights(Vec<i32>);

impl Heights {
    /// Height at the given quantile in thousandths, using the lower nearest rank.
    fn at(&self, per_mille: usize) -> i32 {
        let rank = (self.0.len() - 1) * per_mille / 1000;
        *self.0.get(rank).expect("nonempty survey")
    }

    /// Fraction of columns at or above the natural ground ceiling.
    fn clamped(&self) -> f64 {
        let high = self.0.iter().filter(|&&h| h >= CEILING).count();
        high as f64 / self.0.len() as f64
    }
}

/// Ground heights and habitat counts collected over the survey grid.
struct Survey {
    rules: ContentRules,
    config: WorldgenConfig,
    biomes: BTreeMap<Biome, u64>,
    lines: Vec<String>,
}

impl Survey {
    /// Load the shipped pack once and start with empty totals.
    fn new() -> Self {
        let (rules, config) = pack();
        Self {
            rules,
            config,
            biomes: BTreeMap::new(),
            lines: Vec::new(),
        }
    }

    /// Build a generator for one seed using the shipped rules.
    fn generator(&self, seed: i32) -> TerrainGenerator {
        let mut config = self.config.clone();
        config.seed = seed;
        TerrainGenerator::new(config, &self.rules.blocks.0)
            .expect("shipped terrain")
    }

    /// Sample one seed, accumulate its habitats and return its sorted ground heights.
    fn sample(&mut self, seed: i32) -> Heights {
        let g = self.generator(seed);
        let mut heights = Vec::new();
        for x in (-RADIUS..RADIUS).step_by(STEP) {
            for z in (-RADIUS..RADIUS).step_by(STEP) {
                let (terrain, biome) = g.habitat_at(x, z);
                heights.push(terrain.ground);
                *self.biomes.entry(biome).or_default() += 1;
            }
        }
        heights.sort_unstable();
        let heights = Heights(heights);
        self.lines.push(format!(
            "seed={seed} min={} p01={} p10={} p50={} p90={} p99={} p999={} max={} ground_ge_416={:.5}",
            heights.at(0),
            heights.at(10),
            heights.at(100),
            heights.at(500),
            heights.at(900),
            heights.at(990),
            heights.at(999),
            heights.at(1000),
            heights.clamped(),
        ));
        heights
    }

    /// Fraction of all samples assigned to each habitat, in wire order.
    fn shares(&self) -> Vec<(Biome, f64)> {
        let total = self.biomes.values().sum::<u64>() as f64;
        Biome::ALL
            .into_iter()
            .map(|b| {
                let count = self.biomes.get(&b).copied().unwrap_or_default();
                (b, count as f64 / total)
            })
            .collect()
    }
}

/// Report the height distribution and habitat shares used to tune revision 14.
#[test]
#[ignore = "release survey of eight 12288 by 12288 grids"]
fn height_and_biome_survey() {
    let mut survey = Survey::new();
    let heights: Vec<_> = SEEDS.map(|seed| survey.sample(seed)).into();
    for line in &survey.lines {
        println!("{line}");
    }
    let shares = survey.shares();
    for (biome, share) in &shares {
        println!("{biome:?} {share:.4}");
    }
    // Revision 14 keeps peaks near 384 and leaves tree headroom below 512.
    for (seed, h) in SEEDS.iter().zip(&heights) {
        assert!(h.at(1000) <= CEILING, "seed {seed} peak");
        assert!(h.at(999) <= 400, "seed {seed} p999 {}", h.at(999));
        assert!(h.clamped() < 0.001, "seed {seed} clamp");
    }
    // Compression must preserve the habitat mix: common habitats within 30%,
    // rare ones still present.
    for ((biome, new), (old_biome, old)) in shares.iter().zip(REV13_SHARES) {
        assert_eq!(*biome, old_biome);
        if old >= 0.01 {
            assert!(
                (new / old - 1.).abs() <= 0.30,
                "{biome:?} {old} -> {new:.4}"
            );
        } else {
            assert!(*new > 0., "{biome:?} vanished");
        }
    }
}

/// Every layer from the natural ceiling to the world top is empty in sampled columns.
#[test]
#[ignore = "release generation of 8192 columns above the natural ceiling"]
fn natural_content_stays_below_natural_top() {
    let survey = Survey::new();
    // Every eighth grid line on both axes: 1024 columns per seed.
    let stride = STEP * 8;
    for seed in SEEDS {
        let g = survey.generator(seed);
        for x in (-RADIUS..RADIUS).step_by(stride) {
            for z in (-RADIUS..RADIUS).step_by(stride) {
                for layer in NATURAL_TOP / Chunk::SIZE..ChunkPos::MAX_Y {
                    let (pos, _) = ChunkPos::from_world(IVec3::new(
                        x,
                        layer * Chunk::SIZE,
                        z,
                    ));
                    assert!(
                        matches!(
                            g.generate(pos),
                            Chunk::Uniform(id) if id == BlockId::AIR
                        ),
                        "seed {seed} at {x},{z} layer {layer}"
                    );
                }
            }
        }
    }
}
