//! Generation throughput for surface and underground chunks.

use std::hint::black_box;
use std::sync::Arc;

use criterion::{Criterion, criterion_group, criterion_main};
use glam::IVec3;
use voxel_block::{
    BlockFile, BlockRegistry, FromRon, ModelFile, RegistryBuilder, TextureRef,
    TextureTable,
};
use voxel_chunk::ChunkPos;
use voxel_worldgen::{TerrainGenerator, WorldgenConfig, WorldgenIds};

/// Worldgen settings matching `assets/worldgen.ron`.
const CONFIG: &str = r#"(
    seed: 20261128,
    continent_frequency: 0.002, detail_frequency: 0.02,
    mountain_frequency: 0.006, biome_frequency: 0.0015,
    height_spline: [(-1.0, 10.0), (-0.2, 40.0), (0.3, 70.0), (1.0, 180.0)],
    snow_line: 140, dirt_depth: 3,
    cave_frequency: 0.03, cave_threshold: 0.08, cave_min_depth: 4,
    tree_chance: 0.02,
    ores: [(block: "coal_ore", min_y: -128, max_y: 120, chance: 0.012)],
    blocks: (grass: "grass", snowy_grass: "snowy_grass", dirt: "dirt",
             stone: "stone", sand: "sand", snow: "snow", log: "log",
             leaves: "leaves"),
)"#;

/// Registry holding every block the config names.
fn registry() -> Option<BlockRegistry> {
    let names = [
        "coal_ore",
        "dirt",
        "grass",
        "leaves",
        "log",
        "sand",
        "snow",
        "snowy_grass",
        "stone",
    ];
    let src = r#"(model: "cube", textures: {"all": "t"}, solid: true,
        layer: Opaque)"#;
    let blocks = names
        .iter()
        .map(|n| Some(((*n).to_owned(), BlockFile::from_ron(src).ok()?)))
        .collect::<Option<_>>()?;
    let cube = r#"(shape: Cuboid(from: (0,0,0), to: (16,16,16),
        faces: { Up: (texture: "all", cull: true) }))"#;
    let models = [("cube".to_owned(), ModelFile::from_ron(cube).ok()?)]
        .into_iter()
        .collect();
    let textures = TextureTable(
        [("t".to_owned(), TextureRef::default())]
            .into_iter()
            .collect(),
    );
    RegistryBuilder {
        blocks: &blocks,
        models: &models,
        textures: &textures,
    }
    .build()
    .ok()
}

/// Registers surface and underground generation benchmarks.
fn bench_generate(c: &mut Criterion) {
    let Some(registry) = registry() else { return };
    let Ok(config) = WorldgenConfig::from_ron(CONFIG) else {
        return;
    };
    let Ok(ids) = WorldgenIds::resolve(&config.blocks, &config.ores, &registry)
    else {
        return;
    };
    let g = TerrainGenerator::new(Arc::new(config), ids);
    for (name, pos) in [
        ("worldgen_surface", IVec3::new(0, 1, 0)),
        ("worldgen_underground", IVec3::new(0, -2, 0)),
    ] {
        c.bench_function(name, |b| {
            b.iter(|| g.generate(black_box(ChunkPos(pos))));
        });
    }
}

criterion_group!(benches, bench_generate);
criterion_main!(benches);
