//! Generation throughput for surface and underground chunks.

use std::{
    collections::{HashMap, HashSet},
    hint::black_box,
    sync::Barrier,
};

use criterion::{BatchSize, Criterion, criterion_group, criterion_main};
use glam::{IVec2, IVec3};
use voxel_block::{
    BlockDataFile, BlockId, BlockRegistry, BlockStateFile, FromJson, ModelFile,
    RegistryBuilder, ResourceLocation, TextureRef, TextureTable,
};
use voxel_chunk::{Chunk, ChunkPos, LocalPos};
use voxel_worldgen::{TerrainGenerator, WaterBody, WorldgenConfig};

/// Worldgen settings matching the built-in content.
const CONFIG: &str =
    include_str!("../../../assets/content/data/horizon/worldgen/settings.json");

/// Registry holding every block the config names.
fn registry() -> Option<BlockRegistry> {
    let names = [
        "birch_leaves",
        "birch_log",
        "coal_ore",
        "dirt",
        "fallen_branch",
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
    let registry = registry().expect("benchmark block registry");
    let mut config =
        WorldgenConfig::from_json(CONFIG).expect("bundled worldgen settings");
    config.seed = 20_261_128;
    let g = TerrainGenerator::new(config.clone(), &registry)
        .expect("benchmark terrain generator");
    for (name, pos) in [
        ("worldgen_surface", IVec3::new(0, 1, 0)),
        ("worldgen_underground", IVec3::new(0, -2, 0)),
    ] {
        // Fail before timing when updated terrain moves the named workload away from its fixture.
        let chunk = g.generate(ChunkPos(pos));
        let state = |name| {
            registry.default_state(
                registry.block_by_name(name).expect("fixture block"),
            )
        };
        let mut air = 0;
        let mut rock = 0;
        let mut ores = 0;
        let mut tops = 0;
        let stone = state("stone");
        let ore = [state("iron_ore"), state("coal_ore")];
        let top = [
            state("grass"),
            state("snowy_grass"),
            state("sand"),
            state("gravel"),
        ];
        for cell in (0..Chunk::VOLUME).filter_map(LocalPos::from_index) {
            let id = chunk.get(cell);
            air += usize::from(id == BlockId::AIR);
            rock += usize::from(id == stone);
            ores += usize::from(ore.contains(&id));
            tops += usize::from(top.contains(&id));
        }
        eprintln!(
            "seed {} {name} chunk {pos} air={air} rock={rock} ores={ores} surface_material={tops}",
            g.config().seed
        );
        if pos.y >= 0 {
            assert!(
                air > 0 && tops > 0 && rock > 0,
                "expected a chunk spanning actual ground"
            );
        } else {
            assert!(
                rock > Chunk::VOLUME / 2 && ores > 0,
                "expected underground ore-bearing rock"
            );
        }
        c.bench_function(name, |b| {
            b.iter(|| g.generate(black_box(ChunkPos(pos))));
        });
    }

    // The lake-bound fixture has two named tributaries and a third arm leaving its junction.
    let center = IVec2::new(5329, 2801);
    let junction = Confluence {
        terrain: &g,
        water: registry.default_state(
            registry.block_by_name("water").expect("water block"),
        ),
        chunks: HashMap::new(),
    }
    .verify(center);
    let cold = || {
        TerrainGenerator::new(config.clone(), &registry)
            .expect("benchmark terrain")
    };
    let first = cold();
    assert!(first.water_at(center.x, center.y).is_some());
    assert_eq!(
        first.watershed_cache_stats().builds,
        1,
        "cold point must build a single plan"
    );
    let concurrent = |terrain: &TerrainGenerator| {
        let barrier = Barrier::new(4);
        std::thread::scope(|threads| {
            for worker in 0..4 {
                let barrier = &barrier;
                threads.spawn(move || {
                    barrier.wait();
                    if worker % 2 == 0 {
                        black_box(terrain.surface_height(center.x, center.y));
                    } else {
                        black_box(terrain.generate(junction));
                    }
                });
            }
        });
    };
    let check = cold();
    concurrent(&check);
    assert_eq!(
        check.watershed_cache_stats().builds,
        1,
        "the four requests must share a cold watershed"
    );
    eprintln!(
        "seed {} lake confluence {center}, surface chunk {:?}",
        config.seed, junction.0
    );
    c.bench_function("watershed_cold_confluence_plan", |b| {
        b.iter_batched_ref(
            cold,
            |g| g.water_at(center.x, center.y),
            BatchSize::PerIteration,
        );
    });
    c.bench_function("watershed_hot_confluence_chunk", |b| {
        b.iter(|| g.generate(black_box(junction)));
    });
    c.bench_function("watershed_four_concurrent_cold_requests", |b| {
        b.iter_batched_ref(cold, |g| concurrent(g), BatchSize::PerIteration);
    });
    let route = cold();
    // Generate each actual surface chunk and the chunk above it, including trees that cross the seam.
    for x in (0..=48 * 512).step_by(32) {
        let y = route.surface_height(x, 0);
        let pos = ChunkPos::from_world(IVec3::new(x, y, 0)).0;
        black_box(route.generate(pos));
        black_box(route.generate(ChunkPos(pos.0 + IVec3::Y)));
    }
    let stats = route.watershed_cache_stats();
    assert!(
        stats.builds > stats.peak_entries as u64
            && stats.entries <= stats.peak_entries
    );
    eprintln!(
        "seed {} eastward route x=0..24576 z=0, 769 terrain and 769 overhead chunks: {} builds, {} resident plans, peak {} plans",
        config.seed, stats.builds, stats.entries, stats.peak_entries
    );
}

/// Inspects the generated water connection before any timings are recorded.
struct Confluence<'a> {
    terrain: &'a TerrainGenerator,
    water: BlockId,
    chunks: HashMap<ChunkPos, Chunk>,
}

impl Confluence<'_> {
    /// Requires the complete water column to be filled through its local surface.
    fn wet(&mut self, p: IVec2) -> Option<(i32, i32)> {
        let (WaterBody::River, water) = self.terrain.water_column(p.x, p.y)?
        else {
            return None;
        };
        let (bottom, level) = water.into_inner();
        assert!(bottom <= level);
        for y in bottom..=level {
            let (pos, local) = ChunkPos::from_world(IVec3::new(p.x, y, p.y));
            let chunk = self
                .chunks
                .entry(pos)
                .or_insert_with(|| self.terrain.generate(pos));
            assert_eq!(chunk.get(local), self.water, "dry gap at {p} y={y}");
        }
        Some((bottom, level))
    }

    /// Confirms two upstream anchors and exactly three face-connected arms at the junction perimeter.
    fn verify(&mut self, center: IVec2) -> ChunkPos {
        const R: i32 = 12;
        let (_, level) = self.wet(center).expect("lake-bound junction");
        for source in [IVec2::new(5268, 2680), IVec2::new(5355, 2834)] {
            assert!(
                self.wet(source).is_some(),
                "missing tributary at {source}"
            );
        }
        let mut seen = HashSet::from([center]);
        let mut pending = vec![center];
        while let Some(p) = pending.pop() {
            let (lo, hi) = self.wet(p).expect("connected wet cell");
            for offset in [IVec2::X, IVec2::Y, IVec2::NEG_X, IVec2::NEG_Y] {
                let next = p + offset;
                if (next - center).abs().max_element() <= R
                    && !seen.contains(&next)
                    && self
                        .wet(next)
                        .is_some_and(|(min, max)| min <= hi && lo <= max)
                {
                    seen.insert(next);
                    pending.push(next);
                }
            }
        }
        let rim = (-R..R)
            .map(|i| IVec2::new(i, -R))
            .chain((-R..R).map(|i| IVec2::new(R, i)))
            .chain((-R + 1..=R).rev().map(|i| IVec2::new(i, R)))
            .chain((-R + 1..=R).rev().map(|i| IVec2::new(-R, i)));
        let wet: Vec<_> = rim.map(|p| seen.contains(&(center + p))).collect();
        let arms = wet
            .iter()
            .zip(wet.iter().cycle().skip(1))
            .filter(|(a, b)| !**a && **b)
            .count();
        assert_eq!(arms, 3, "expected two tributaries and a trunk at {center}");
        ChunkPos::from_world(IVec3::new(center.x, level, center.y)).0
    }
}

criterion_group!(benches, bench_generate);
criterion_main!(benches);
