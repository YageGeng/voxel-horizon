//! Meshing throughput for a typical surface chunk and a worst-case
//! noisy chunk.

use std::collections::{BTreeMap, HashMap};
use std::hint::black_box;
use std::sync::Arc;

use criterion::{Criterion, criterion_group, criterion_main};
use voxel_block::{
    BlockDataFile, BlockId, BlockRegistry, BlockStateFile, FromJson, ModelFile,
    RegistryBuilder, ResourceLocation, TextureRef, TextureTable,
};
use voxel_chunk::{Chunk, ChunkNeighborhood};
use voxel_mesh::{ChunkMesher, MeshScratch};

/// Full cube model shared by every benchmark block.
const CUBE: &str = r#"{"elements":[{"from":[0,0,0],"to":[16,16,16],"faces":{
    "up":{"texture":"block/t","cullface":"up"},
    "down":{"texture":"block/t","cullface":"down"},
    "north":{"texture":"block/t","cullface":"north"},
    "south":{"texture":"block/t","cullface":"south"},
    "east":{"texture":"block/t","cullface":"east"},
    "west":{"texture":"block/t","cullface":"west"}}}]}"#;

/// Builds a registry with stone, leaves and glass.
fn registry() -> Option<BlockRegistry> {
    let id = |s: &str| s.parse::<ResourceLocation>().ok();
    let blocks = [
        ("glass", "translucent"),
        ("leaves", "cutout"),
        ("stone", "opaque"),
    ];
    let states = blocks
        .iter()
        .map(|(n, _)| {
            let src = r#"{"variants":{"":{"model":"block/cube"}}}"#;
            Some((id(n)?, BlockStateFile::from_json(src).ok()?))
        })
        .collect::<Option<BTreeMap<_, _>>>()?;
    let data = blocks
        .iter()
        .map(|(n, layer)| {
            let src = format!(
                r#"{{"solid":true,"render_layer":"{layer}","cull_same":true}}"#
            );
            Some((id(n)?, BlockDataFile::from_json(&src).ok()?))
        })
        .collect::<Option<BTreeMap<_, _>>>()?;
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

    for (name, chunk) in [("mesh_surface", surface), ("mesh_noise", noise)] {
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
