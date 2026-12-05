//! Meshing throughput for a typical surface chunk, a worst-case noisy chunk
//! and a chunk of still and flowing water.

use std::collections::{BTreeMap, HashMap};
use std::hint::black_box;
use std::sync::Arc;

use criterion::{Criterion, criterion_group, criterion_main};
use voxel_block::{
    BlockDataFile, BlockId, BlockRegistry, BlockStateFile, FromJson, ModelFile,
    RegistryBuilder, ResourceLocation, TextureRef, TextureTable,
};
use voxel_chunk::{
    Chunk, ChunkNeighborhood, ChunkPos, SkyHeights, SkyNeighborhood, SkyScan,
};
use voxel_mesh::{ChunkMesher, MeshScratch};

/// Full cube model shared by every benchmark block.
const CUBE: &str = r#"{"elements":[{"from":[0,0,0],"to":[16,16,16],"faces":{
    "up":{"texture":"block/t","cullface":"up"},
    "down":{"texture":"block/t","cullface":"down"},
    "north":{"texture":"block/t","cullface":"north"},
    "south":{"texture":"block/t","cullface":"south"},
    "east":{"texture":"block/t","cullface":"east"},
    "west":{"texture":"block/t","cullface":"west"}}}]}"#;

/// Builds a registry with stone, leaves, glass and the shipped water.
fn registry() -> Option<BlockRegistry> {
    let id = |s: &str| s.parse::<ResourceLocation>().ok();
    let blocks = [
        ("glass", "translucent"),
        ("leaves", "cutout"),
        ("stone", "opaque"),
    ];
    let states = blocks
        .iter()
        .map(|(n, _)| *n)
        .chain(["water"])
        .map(|n| {
            let src = r#"{"variants":{"":{"model":"block/cube"}}}"#;
            Some((id(n)?, BlockStateFile::from_json(src).ok()?))
        })
        .collect::<Option<BTreeMap<_, _>>>()?;
    let mut data = blocks
        .iter()
        .map(|(n, layer)| {
            let src = format!(
                r#"{{"solid":true,"render_layer":"{layer}","cull_same":true}}"#
            );
            Some((id(n)?, BlockDataFile::from_json(&src).ok()?))
        })
        .collect::<Option<BTreeMap<_, _>>>()?;
    // Shipped water, so the fluid path meshes its real levels and flow texture.
    data.insert(
        id("water")?,
        BlockDataFile::from_json(include_str!(
            "../../../assets/content/data/horizon/block/water.json"
        ))
        .ok()?,
    );
    let fluids = TextureTable(HashMap::from([(
        id("horizon:fluid/water_flow")?,
        TextureRef { base_layer: 1 },
    )]));
    let models =
        HashMap::from([(id("block/cube")?, ModelFile::from_json(CUBE).ok()?)]);
    let textures = TextureTable(HashMap::from([(
        id("block/t")?,
        TextureRef { base_layer: 0 },
    )]));
    RegistryBuilder::builder()
        .states(&states)
        .data(&data)
        .models(&models)
        .textures(&textures)
        .tags(&BTreeMap::new())
        .fluid_textures(Some(&fluids))
        .build()
        .build()
        .ok()
}

/// Deterministic xorshift generator so runs are comparable.
struct Rng(u32);

impl Rng {
    /// Next pseudo-random value.
    fn next(&mut self) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        self.0
    }
}

/// Registers the surface and noise meshing benchmarks.
fn bench_mesh(c: &mut Criterion) {
    let Some(r) = registry() else { return };
    let stone = BlockId(3);
    let leaves = BlockId(2);
    let glass = BlockId(1);
    let mut rng = Rng(0x9e37_79b9);

    // Lower half stone, a sprinkle of leaves and glass on the surface.
    let surface = Chunk::from_fn(|p| {
        let y = p.as_ivec3().y;
        match (y, rng.next() % 8) {
            (..16, _) => stone,
            (16, 0) => leaves,
            (16, 1) => glass,
            _ => BlockId::AIR,
        }
    });
    let noise = Chunk::from_fn(|_| match rng.next() % 4 {
        0 => stone,
        1 => leaves,
        _ => BlockId::AIR,
    });
    // A sea over a stone bed beside a shallow stream whose levels fall toward +x.
    let Some(water) = r.block_by_name("water").map(|b| r.default_state(b))
    else {
        return;
    };
    let shore = Chunk::from_fn(|local| {
        let p = local.as_ivec3();
        let level = u8::try_from(p.x - 15).map_or(7, |n| n.min(7));
        match (p.x, p.y) {
            (_, ..6) => stone,
            (..16, ..=12) => water,
            (16.., 6) => r
                .with_property(water, "level", &level.to_string())
                .unwrap_or(water),
            _ => BlockId::AIR,
        }
    });

    // Exercise the production daylight path on a relief with no lateral entry into shadow.
    let hill = Arc::new(Chunk::from_fn(|local| {
        let p = local.as_ivec3();
        if p.y < 10 + p.x.min(31 - p.x) / 4 + p.z.min(31 - p.z) / 4 {
            stone
        } else {
            BlockId::AIR
        }
    }));
    let air = Arc::new(Chunk::Uniform(BlockId::AIR));
    let bed = Arc::new(Chunk::Uniform(stone));
    let layers = std::array::from_fn(|i| match i as i32 + ChunkPos::MIN_Y {
        ..=-1 => bed.as_ref(),
        0 => hill.as_ref(),
        _ => air.as_ref(),
    });
    let profile = Arc::new(SkyHeights::from(&SkyScan {
        layers,
        registry: &r,
    }));
    let sky = SkyNeighborhood::from_columns(|_| Some(Arc::clone(&profile)));
    let mut hood = ChunkNeighborhood::new(Arc::clone(&hill));
    for (offset, _) in ChunkPos::default().neighbors() {
        hood.insert(
            offset,
            Arc::clone(match offset.y {
                -1 => &bed,
                0 => &hill,
                _ => &air,
            }),
        );
    }
    let mut scratch = MeshScratch::default();
    c.bench_function("mesh_daylit_hill", |b| {
        b.iter(|| {
            ChunkMesher {
                registry: &r,
                neighborhood: black_box(&hood),
                scratch: &mut scratch,
            }
            .build_with_sky(ChunkPos::default(), black_box(&sky))
        })
    });

    for (name, chunk) in [
        ("mesh_surface", surface),
        ("mesh_noise", noise),
        ("mesh_water", shore),
    ] {
        let hood = ChunkNeighborhood::new(Arc::new(chunk));
        let mut scratch = MeshScratch::new();
        c.bench_function(name, |b| {
            b.iter(|| {
                ChunkMesher {
                    registry: &r,
                    neighborhood: black_box(&hood),
                    scratch: &mut scratch,
                }
                .build()
            });
        });
    }
}

criterion_group!(benches, bench_mesh);
criterion_main!(benches);
