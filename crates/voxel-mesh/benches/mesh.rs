//! Meshing throughput for a typical surface chunk and a worst-case
//! noisy chunk.

use std::collections::{BTreeMap, HashMap};
use std::hint::black_box;
use std::sync::Arc;

use criterion::{Criterion, criterion_group, criterion_main};
use voxel_block::{
    BlockFile, BlockId, BlockRegistry, FromRon, ModelFile, RegistryBuilder,
    TextureRef, TextureTable,
};
use voxel_chunk::{Chunk, ChunkNeighborhood};
use voxel_mesh::{ChunkMesher, MeshScratch};

/// Full cube model shared by every benchmark block.
const CUBE: &str = r#"(shape: Cuboid(from: (0,0,0), to: (16,16,16), faces: {
    Up: (texture: "t", cull: true), Down: (texture: "t", cull: true),
    North: (texture: "t", cull: true), South: (texture: "t", cull: true),
    East: (texture: "t", cull: true), West: (texture: "t", cull: true)}))"#;

/// Builds a registry with stone, leaves and glass.
fn registry() -> Option<BlockRegistry> {
    let block = |layer: &str| {
        BlockFile::from_ron(&format!(
            r#"(model: "cube", textures: {{"t": "t"}}, solid: true,
                layer: {layer}, cull_same: true)"#
        ))
        .ok()
    };
    let blocks = BTreeMap::from([
        ("glass".to_owned(), block("Translucent")?),
        ("leaves".to_owned(), block("Cutout")?),
        ("stone".to_owned(), block("Opaque")?),
    ]);
    let models =
        HashMap::from([("cube".to_owned(), ModelFile::from_ron(CUBE).ok()?)]);
    let textures = TextureTable(HashMap::from([(
        "t".to_owned(),
        TextureRef {
            base_layer: 0,
            frames: 1,
            frame_ms: 0,
        },
    )]));
    RegistryBuilder {
        blocks: &blocks,
        models: &models,
        textures: &textures,
    }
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
