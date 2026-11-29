//! Generation throughput for surface and underground chunks.

use std::hint::black_box;
use std::sync::Arc;

use criterion::{Criterion, criterion_group, criterion_main};
use glam::IVec3;
use voxel_block::{
    BlockDataFile, BlockRegistry, BlockStateFile, FromJson, ModelFile,
    RegistryBuilder, ResourceLocation, TextureRef, TextureTable,
};
use voxel_chunk::ChunkPos;
use voxel_worldgen::{TerrainGenerator, WorldgenConfig, WorldgenIds};

/// Worldgen settings matching the built-in content.
const CONFIG: &str =
    include_str!("../../../assets/content/data/horizon/worldgen/settings.json");

/// Registry holding every block the config names.
fn registry() -> Option<BlockRegistry> {
    let names = [
        "coal_ore",
        "dirt",
        "grass",
        "iron_ore",
        "leaves",
        "log",
        "sand",
        "snow",
        "snowy_grass",
        "stone",
    ];
    let id = |s: &str| s.parse::<ResourceLocation>().ok();
    let states = names
        .iter()
        .map(|n| {
            let src = r#"{"variants":{"":{"model":"block/cube"}}}"#;
            Some((id(n)?, BlockStateFile::from_json(src).ok()?))
        })
        .collect::<Option<_>>()?;
    let data = names
        .iter()
        .map(|n| {
            let src = r#"{"solid":true,"render_layer":"opaque"}"#;
            Some((id(n)?, BlockDataFile::from_json(src).ok()?))
        })
        .collect::<Option<_>>()?;
    let cube = r#"{"elements":[{"from":[0,0,0],"to":[16,16,16],
        "faces":{"up":{"texture":"block/t","cullface":"up"}}}]}"#;
    let models = [(id("block/cube")?, ModelFile::from_json(cube).ok()?)]
        .into_iter()
        .collect();
    let textures = TextureTable(
        [(id("block/t")?, TextureRef::default())]
            .into_iter()
            .collect(),
    );
    RegistryBuilder::builder()
        .states(&states)
        .data(&data)
        .models(&models)
        .textures(&textures)
        .tags(&std::collections::BTreeMap::new())
        .build()
        .build()
        .ok()
}

/// Registers surface and underground generation benchmarks.
fn bench_generate(c: &mut Criterion) {
    let Some(registry) = registry() else { return };
    let Ok(config) = WorldgenConfig::from_json(CONFIG) else {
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
