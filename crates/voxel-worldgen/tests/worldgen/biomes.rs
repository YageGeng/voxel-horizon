//! Biome colors blend across edges and biome surfaces interleave where biomes meet.

use voxel_worldgen::{Biome, BiomeColors, BiomePalette, TerrainGenerator};

use super::common::{REFERENCE_SEED, generator_with_seed, registry, settings};

/// Columns of the sampled square, every `STEP` blocks along x.
const SPAN: i32 = 2048;

/// Neighboring columns differ by only a few color levels across 100-level biome edges, so
/// each edge spreads over a dozen or more blocks, and every biome's pure color appears in
/// the sampled square. The palette is the test's own, so retuning the pack's colors
/// cannot fail it.
#[test]
fn biome_colors_change_smoothly_between_neighbors() {
    // Biomes that can touch differ by 50 or 100 levels in every channel.
    let colors = |v: u8| BiomeColors {
        grass: [v; 3],
        foliage: [v; 3],
        water: [v; 3],
    };
    let palette = BiomePalette {
        plains: colors(100),
        forest: colors(150),
        desert: colors(50),
        snowy: colors(200),
    };
    let mut config = settings(REFERENCE_SEED);
    config.biome_colors = Some(palette.clone());
    let g = TerrainGenerator::new(config, &registry()).expect("generator");
    let mut largest = 0;
    let mut seen = [false; 4];
    for z in (-SPAN..SPAN).step_by(64) {
        let mut previous = g.biome_colors(-SPAN, z).expect("colors");
        for x in -SPAN + 1..SPAN {
            let colors = g.biome_colors(x, z).expect("colors");
            for (p, q) in previous.grass.into_iter().zip(colors.grass) {
                largest = largest.max(p.abs_diff(q));
            }
            for (i, pure) in [
                palette.plains,
                palette.forest,
                palette.desert,
                palette.snowy,
            ]
            .iter()
            .enumerate()
            {
                seen[i] |= colors == *pure;
            }
            previous = colors;
        }
    }
    // About 6 at the shipped blend width; a band a third as wide would step about 18.
    assert!(largest <= 8, "largest step between neighbors: {largest}");
    assert_eq!(seen, [true; 4]);
}

/// Along rows crossing a biome edge, edge noise interleaves the two biomes: some row
/// switches away from a biome and back within a short stretch.
#[test]
fn biome_edges_interleave() {
    let (g, _) = generator_with_seed(REFERENCE_SEED);
    let mut interleaved = 0;
    for z in (-SPAN..SPAN).step_by(64) {
        // Start and biome of each run of equal biomes along the row.
        let mut runs: Vec<(i32, Biome)> = Vec::new();
        for x in -SPAN..SPAN {
            let biome = g.biome(x, z);
            if runs.last().is_none_or(|run| run.1 != biome) {
                runs.push((x, biome));
            }
        }
        interleaved += runs
            .windows(3)
            .filter(|w| w[0].1 == w[2].1 && w[2].0 - w[1].0 < 48)
            .count();
    }
    assert!(interleaved > 0, "no interleaved biome edge");
}

/// A pack without biome colors keeps every block's fixed tints.
#[test]
fn packs_without_biome_colors_have_none() {
    let mut config = settings(REFERENCE_SEED);
    config.biome_colors = None;
    let g = TerrainGenerator::new(config, &registry()).expect("generator");
    assert_eq!(g.biome_colors(0, 0), None);
}
