//! Builds chunk meshes from neighbourhood snapshots on worker threads.

use std::cell::RefCell;

use glam::{IVec3, Vec3};
use voxel_block::{BlockId, BlockRegistry, Layer};
use voxel_chunk::{ChunkNeighborhood, PaddedBlocks};

use crate::ao::AoSampler;
use crate::{ChunkMeshData, MeshBuffers};

/// Reusable per-thread working memory for meshing.
#[derive(Debug, Default)]
pub struct MeshScratch {
    padded: PaddedBlocks,
    /// Quad counts of the previous build, used as capacity hints.
    last_solid_quads: usize,
    last_translucent_quads: usize,
}

thread_local! {
    /// One scratch per worker thread, so meshing allocates no 39 KB
    /// padded array per chunk.
    static SCRATCH: RefCell<MeshScratch> = RefCell::new(MeshScratch::new());
}

impl MeshScratch {
    /// Fresh scratch with an all-air padded array.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Runs `f` with the calling thread's scratch.
    pub fn with_thread_local<R>(f: impl FnOnce(&mut MeshScratch) -> R) -> R {
        SCRATCH.with(|scratch| f(&mut scratch.borrow_mut()))
    }
}

/// Builds one chunk's mesh from a neighbourhood snapshot.
pub struct ChunkMesher<'a> {
    /// Baked block states.
    pub registry: &'a BlockRegistry,
    /// The chunk and its neighbours.
    pub neighborhood: &'a ChunkNeighborhood,
    /// Working memory.
    pub scratch: &'a mut MeshScratch,
}

impl ChunkMesher<'_> {
    /// Emits every visible face, split into solid and translucent
    /// buffers.
    #[must_use]
    pub fn build(self) -> ChunkMeshData {
        if self.has_nothing_visible() {
            return ChunkMeshData::default();
        }
        let registry = self.registry;
        let scratch = self.scratch;
        self.neighborhood.materialize(&mut scratch.padded);
        let blocks = &scratch.padded;
        let ao = AoSampler { registry, blocks };
        let mut data = ChunkMeshData {
            solid: MeshBuffers::with_quad_capacity(scratch.last_solid_quads),
            translucent: MeshBuffers::with_quad_capacity(
                scratch.last_translucent_quads,
            ),
        };
        for y in 0..32 {
            for z in 0..32 {
                // Rows are contiguous in x, so one lookup per row suffices.
                let Some(row) = PaddedBlocks::index(0, y, z) else {
                    continue;
                };
                for (x, index) in (0..32).zip(row..) {
                    let id = blocks.at(index);
                    if id != BlockId::AIR {
                        FaceEmitter {
                            registry,
                            blocks,
                            ao: &ao,
                        }
                        .emit(
                            index,
                            IVec3::new(x, y, z),
                            id,
                            &mut data,
                        );
                    }
                }
            }
        }
        scratch.last_solid_quads = data.solid.quad_count();
        scratch.last_translucent_quads = data.translucent.quad_count();
        data
    }

    /// True when the centre is all air, or one full-occluding state
    /// buried by six identical face neighbours.
    fn has_nothing_visible(&self) -> bool {
        let Some(id) = self.neighborhood.center().uniform() else {
            return false;
        };
        if id == BlockId::AIR {
            return true;
        }
        let buried = [
            IVec3::X,
            IVec3::NEG_X,
            IVec3::Y,
            IVec3::NEG_Y,
            IVec3::Z,
            IVec3::NEG_Z,
        ]
        .into_iter()
        .all(|o| {
            self.neighborhood
                .chunk(o)
                .and_then(voxel_chunk::Chunk::uniform)
                .is_some_and(|n| self.registry.state(n).is_full_occluder())
        });
        buried && self.registry.state(id).is_full_occluder()
    }
}

/// Emits the faces of one block.
struct FaceEmitter<'a> {
    registry: &'a BlockRegistry,
    blocks: &'a PaddedBlocks,
    ao: &'a AoSampler<'a>,
}

impl FaceEmitter<'_> {
    /// Appends the visible faces of block `id` (at flat padded index
    /// `index`, chunk cell `cell`) to `data`.
    fn emit(
        &self,
        index: usize,
        cell: IVec3,
        id: BlockId,
        data: &mut ChunkMeshData,
    ) {
        let state = self.registry.state(id);
        if state.faces.is_empty() {
            return;
        }
        let cull_same = self.registry.block_of(id).cull_same;
        let translucent = state.layer == Layer::Translucent;
        let origin = cell.as_vec3();
        for face in &state.faces {
            if let Some(side) = face.cull {
                let neighbor = self.blocks.at(index
                    .wrapping_add_signed(PaddedBlocks::offset(side.normal())));
                let hidden = self
                    .registry
                    .state(neighbor)
                    .occludes
                    .get(side.opposite().index())
                    .copied()
                    .unwrap_or(false);
                if hidden
                    || (cull_same && self.registry.same_block(id, neighbor))
                {
                    continue;
                }
            }
            let levels = face.ao_face.map_or([3; 4], |side| {
                self.ao.levels(index, side, &face.corners)
            });
            let buffers = if translucent {
                let center = face.corners.iter().copied().sum::<Vec3>() / 4.0;
                data.translucent.quad_centers.push(origin + center);
                &mut data.translucent
            } else {
                &mut data.solid
            };
            buffers.push_face(origin, face, levels);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, HashMap};
    use std::sync::Arc;

    use glam::{IVec3, Vec3};
    use voxel_block::{
        BlockFile, BlockId, BlockRegistry, FromRon, ModelFile, RegistryBuilder,
        TextureRef, TextureTable,
    };
    use voxel_chunk::{Chunk, ChunkNeighborhood, LocalPos};

    use super::*;
    use crate::ChunkMeshData;

    const CUBE: &str = r#"(shape: Cuboid(from: (0,0,0), to: (16,16,16), faces: {
        Up: (texture: "all", cull: true), Down: (texture: "all", cull: true),
        North: (texture: "all", cull: true), South: (texture: "all", cull: true),
        East: (texture: "all", cull: true), West: (texture: "all", cull: true)}))"#;

    const SLAB: &str = r#"(shape: Cuboid(from: (0,0,0), to: (16,8,16), faces: {
        Up: (texture: "all", cull: false), Down: (texture: "all", cull: true),
        North: (texture: "all", cull: true), South: (texture: "all", cull: true),
        East: (texture: "all", cull: true), West: (texture: "all", cull: true)}))"#;

    fn registry() -> BlockRegistry {
        let block = |tex: &str, layer: &str, extra: &str| {
            BlockFile::from_ron(&format!(
                r#"(model: "cube", textures: {{"all": "{tex}"}},
                    solid: true, layer: {layer} {extra})"#
            ))
            .unwrap()
        };
        let blocks = BTreeMap::from([
            (
                "glass".to_owned(),
                block("glass", "Translucent", ", cull_same: true"),
            ),
            ("leaves".to_owned(), block("leaves", "Cutout", "")),
            ("stone".to_owned(), block("stone", "Opaque", "")),
            (
                "slab".to_owned(),
                BlockFile::from_ron(
                    r#"(model: "slab", textures: {"all": "stone"},
                        solid: true, layer: Opaque)"#,
                )
                .unwrap(),
            ),
        ]);
        let models = HashMap::from([
            ("cube".to_owned(), ModelFile::from_ron(CUBE).unwrap()),
            ("slab".to_owned(), ModelFile::from_ron(SLAB).unwrap()),
        ]);
        let still = |layer| TextureRef { base_layer: layer };
        let textures = TextureTable(HashMap::from([
            ("stone".to_owned(), still(0)),
            ("leaves".to_owned(), still(1)),
            ("glass".to_owned(), TextureRef { base_layer: 3 }),
        ]));
        RegistryBuilder {
            blocks: &blocks,
            models: &models,
            textures: &textures,
        }
        .build()
        .unwrap()
    }

    fn near<const N: usize>(a: [f32; N], b: [f32; N]) -> bool {
        a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-6)
    }

    fn id(r: &BlockRegistry, name: &str) -> BlockId {
        r.default_state(r.block_by_name(name).unwrap())
    }

    fn chunk_with(cells: &[([u32; 3], BlockId)]) -> Chunk {
        let mut c = Chunk::Uniform(BlockId::AIR);
        for ([x, y, z], id) in cells {
            c.set(LocalPos::new(*x, *y, *z).unwrap(), *id);
        }
        c
    }

    fn mesh_hood(r: &BlockRegistry, hood: &ChunkNeighborhood) -> ChunkMeshData {
        let mut scratch = MeshScratch::new();
        ChunkMesher {
            registry: r,
            neighborhood: hood,
            scratch: &mut scratch,
        }
        .build()
    }

    fn mesh(r: &BlockRegistry, cells: &[([u32; 3], BlockId)]) -> ChunkMeshData {
        mesh_hood(r, &ChunkNeighborhood::new(Arc::new(chunk_with(cells))))
    }

    #[test]
    fn single_block_has_six_quads() {
        let r = registry();
        let m = mesh(&r, &[([1, 1, 1], id(&r, "stone"))]);
        assert_eq!(m.solid.quad_count(), 6);
        assert_eq!(m.solid.indices.len(), 36);
        assert_eq!(m.solid.positions.len(), 24);
        assert!(m.translucent.is_empty());
    }

    #[test]
    fn adjacent_blocks_share_hidden_faces() {
        let r = registry();
        let s = id(&r, "stone");
        assert_eq!(
            mesh(&r, &[([1, 1, 1], s), ([2, 1, 1], s)])
                .solid
                .quad_count(),
            10
        );
    }

    #[test]
    fn cutout_face_is_culled_by_opaque_only() {
        let r = registry();
        let m = mesh(
            &r,
            &[([1, 1, 1], id(&r, "stone")), ([2, 1, 1], id(&r, "leaves"))],
        );
        assert_eq!(m.solid.quad_count(), 11);
    }

    #[test]
    fn glass_culls_same_block() {
        let r = registry();
        let g = id(&r, "glass");
        let m = mesh(&r, &[([1, 1, 1], g), ([2, 1, 1], g)]);
        assert_eq!(m.translucent.quad_count(), 10);
        assert_eq!(m.solid.quad_count(), 0);
    }

    #[test]
    fn translucent_records_quad_centers() {
        let r = registry();
        let m = mesh(&r, &[([1, 1, 1], id(&r, "glass"))]);
        assert_eq!(
            m.translucent.quad_centers.len(),
            m.translucent.quad_count()
        );
        assert!(
            m.translucent
                .quad_centers
                .contains(&Vec3::new(1.5, 2.0, 1.5))
        );
        assert!(m.solid.quad_centers.is_empty());
    }

    #[test]
    fn ao_corner_fully_occluded_is_level_zero() {
        let r = registry();
        let s = id(&r, "stone");
        let m = mesh(&r, &[([1, 0, 1], s), ([0, 1, 1], s), ([1, 1, 0], s)]);
        let b = &m.solid;
        let i = (0..b.positions.len())
            .find(|&i| {
                near(b.positions[i], [1.0, 1.0, 1.0])
                    && near(b.normals[i], [0.0, 1.0, 0.0])
            })
            .unwrap();
        assert!((b.uv1[i][1] - MeshBuffers::AO_BRIGHTNESS[0]).abs() < 1e-6);
    }

    #[test]
    fn ao_flips_quad_toward_bright_diagonal() {
        let r = registry();
        let s = id(&r, "stone");
        // One occluder darkens a single corner of the top face.
        let m = mesh(&r, &[([1, 0, 1], s), ([0, 1, 0], s)]);
        let b = &m.solid;
        let top = (0..b.quad_count())
            .find(|q| near(b.normals[q * 4], [0.0, 1.0, 0.0]))
            .unwrap();
        let tri = &b.indices[top * 6..top * 6 + 6];
        let dark = (0..4u32)
            .find(|v| b.uv1[top * 4 + *v as usize][1] < 1.0)
            .unwrap()
            + u32::try_from(top * 4).unwrap();
        // The dark corner must not lie on the shared diagonal.
        let shared: Vec<u32> = tri[..3]
            .iter()
            .filter(|v| tri[3..].contains(v))
            .copied()
            .collect();
        assert!(!shared.contains(&dark), "{tri:?} dark {dark}");
    }

    #[test]
    fn slab_side_top_corners_lean_up() {
        let r = registry();
        // A slab on a stone floor: the side's bottom corners touch the
        // floor row, its top corners face open air.
        let mut cells = vec![([5, 5, 5], id(&r, "slab"))];
        for x in 4..7 {
            for z in 4..7 {
                cells.push(([x, 4, z], id(&r, "stone")));
            }
        }
        let m = mesh(&r, &cells);
        let b = &m.solid;
        let top_side: Vec<f32> = (0..b.positions.len())
            .filter(|&i| {
                (b.positions[i][1] - 5.5).abs() < 1e-6
                    && near(b.normals[i], [0.0, 0.0, -1.0])
            })
            .map(|i| b.uv1[i][1])
            .collect();
        assert_eq!(top_side.len(), 2);
        assert!(
            top_side.iter().all(|c| (c - 1.0).abs() < 1e-6),
            "{top_side:?}"
        );
    }

    #[test]
    fn open_face_has_full_brightness() {
        let r = registry();
        let m = mesh(&r, &[([5, 5, 5], id(&r, "stone"))]);
        assert!(m.solid.uv1.iter().all(|uv| (uv[1] - 1.0).abs() < 1e-6));
    }

    #[test]
    fn neighbor_chunk_blocks_cull_border_face() {
        let r = registry();
        let s = id(&r, "stone");
        let mut hood =
            ChunkNeighborhood::new(Arc::new(chunk_with(&[([31, 0, 0], s)])));
        hood.insert(IVec3::X, Arc::new(chunk_with(&[([0, 0, 0], s)])));
        assert_eq!(mesh_hood(&r, &hood).solid.quad_count(), 5);
    }

    #[test]
    fn uniform_air_chunk_is_empty() {
        let r = registry();
        assert!(mesh(&r, &[]).is_empty());
    }

    #[test]
    fn uniform_stone_without_neighbors_draws_its_shell() {
        let r = registry();
        let hood =
            ChunkNeighborhood::new(Arc::new(Chunk::Uniform(id(&r, "stone"))));
        assert_eq!(mesh_hood(&r, &hood).solid.quad_count(), 32 * 32 * 6);
    }

    #[test]
    fn buried_uniform_stone_is_skipped() {
        let r = registry();
        let stone = Arc::new(Chunk::Uniform(id(&r, "stone")));
        let mut hood = ChunkNeighborhood::new(Arc::clone(&stone));
        for o in [
            IVec3::X,
            IVec3::NEG_X,
            IVec3::Y,
            IVec3::NEG_Y,
            IVec3::Z,
            IVec3::NEG_Z,
        ] {
            hood.insert(o, Arc::clone(&stone));
        }
        assert!(mesh_hood(&r, &hood).is_empty());
    }

    #[test]
    fn uv1_holds_layer_and_ao() {
        let r = registry();
        let s = id(&r, "stone");
        let m = mesh(&r, &[([1, 0, 1], s), ([0, 1, 1], s), ([1, 1, 0], s)]);
        let b = &m.solid;
        // stone uses array layer 0; the occluded corner of its top face is
        // the darkest.
        assert!(b.uv1.iter().all(|uv| uv[0].abs() < 1e-6));
        let i = (0..b.positions.len())
            .find(|&i| {
                near(b.positions[i], [1.0, 1.0, 1.0])
                    && near(b.normals[i], [0.0, 1.0, 0.0])
            })
            .unwrap();
        assert!((b.uv1[i][1] - MeshBuffers::AO_BRIGHTNESS[0]).abs() < 1e-6);
    }

    #[test]
    fn glass_uv1_names_its_base_layer() {
        let r = registry();
        let m = mesh(&r, &[([1, 1, 1], id(&r, "glass"))]);
        // glass sits at base layer 3 with 4 frames; frames no longer ride
        // on vertices.
        assert!(m.translucent.uv1.iter().all(|uv| near(*uv, [3.0, 1.0])));
    }

    #[test]
    fn thread_local_scratch_meshes() {
        let r = registry();
        let hood = ChunkNeighborhood::new(Arc::new(chunk_with(&[(
            [1, 1, 1],
            id(&r, "stone"),
        )])));
        let m = MeshScratch::with_thread_local(|scratch| {
            ChunkMesher {
                registry: &r,
                neighborhood: &hood,
                scratch,
            }
            .build()
        });
        assert_eq!(m.solid.quad_count(), 6);
    }
}
