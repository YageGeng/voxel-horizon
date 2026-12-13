//! Measure the shipping regional sampler without counting asset loading or registry compilation.
use criterion::{
    BatchSize, Criterion, Throughput, criterion_group, criterion_main,
};
use glam::IVec3;
use std::{hint::black_box, path::Path};
use voxel_assets::ContentRules;
use voxel_chunk::{ChunkPos, SkyScan};
use voxel_worldgen::TerrainGenerator;

/// Compare first contact with a region, cached surface slices and complete vertical stacks.
fn bench_generate(c: &mut Criterion) {
    let rules = ContentRules::load_dir(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/content"),
    )
    .expect("bundled content");
    let config = serde_json::from_str::<voxel_worldgen::WorldgenConfig>(
        &rules.worldgen.0,
    )
    .expect("regional settings");
    let fresh = || {
        TerrainGenerator::new(config.clone(), &rules.blocks.0)
            .expect("compile terrain")
    };
    let generator = fresh();
    let pos =
        ChunkPos::from_world(IVec3::new(0, generator.surface_height(0, 0), 0))
            .0;
    let _ = generator.generate(pos);
    c.bench_function("regional/cold_surface", |b| {
        b.iter_batched(
            fresh,
            |g| black_box(g.generate_with_connections(pos)),
            BatchSize::SmallInput,
        )
    });
    c.bench_function("regional/warm_surface", |b| {
        b.iter(|| {
            black_box(generator.generate_with_connections(black_box(pos)))
        })
    });
    let mut group = c.benchmark_group("regional/full_stack");
    group.throughput(Throughput::Elements(SkyScan::LAYERS as u64));
    group.bench_function("cold", |b| {
        b.iter_batched(
            fresh,
            |g| {
                for y in ChunkPos::MIN_Y..ChunkPos::MAX_Y {
                    black_box(
                        g.generate_with_connections(ChunkPos(pos.0.with_y(y))),
                    );
                }
            },
            BatchSize::SmallInput,
        )
    });
    group.finish();
}

criterion_group!(benches, bench_generate);
criterion_main!(benches);
