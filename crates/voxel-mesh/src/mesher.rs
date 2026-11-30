//! Builds chunk meshes from neighbourhood snapshots on worker threads.

use std::cell::RefCell;

use glam::{IVec3, Vec3};
use typed_builder::TypedBuilder;
use voxel_block::{Aabb, BlockId, BlockRegistry, Face, Layer, ViewMedium};
use voxel_chunk::{ChunkNeighborhood, ChunkPos, PaddedBlocks};

use crate::ao::AoSampler;
use crate::greedy::FaceMask;
use crate::water::WaterRuns;
use crate::{ChunkMeshData, MeshBuffers};

/// Reusable per-thread working memory for meshing.
#[derive(Debug, Default)]
pub struct MeshScratch {
    padded: PaddedBlocks,
    /// Full faces awaiting the greedy merge.
    mask: FaceMask,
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
    /// Builds a standalone chunk at the world origin.
    #[must_use]
    pub fn build(self) -> ChunkMeshData {
        self.build_at(ChunkPos::default())
    }

    /// Builds a chunk at its absolute position, retaining chunk-local output vertices.
    #[must_use]
    pub fn build_at(self, position: ChunkPos) -> ChunkMeshData {
        if self.has_nothing_visible() {
            let mut data = ChunkMeshData::default();
            // A buried uniform ocean chunk still attenuates light through its interior.
            if self.neighborhood.center().uniform().is_some_and(|id| {
                self.registry.block_of(id).view_medium == ViewMedium::Water
            }) {
                let min = position.origin().as_vec3();
                data.water.push(Aabb {
                    min,
                    max: min + Vec3::splat(voxel_chunk::Chunk::SIZE as f32),
                });
            }
            return data;
        }
        let registry = self.registry;
        let scratch = self.scratch;
        self.neighborhood.materialize(&mut scratch.padded);
        scratch.mask.begin();
        let blocks = &scratch.padded;
        let ao = AoSampler { registry, blocks };
        let emitter = FaceEmitter::builder()
            .registry(registry)
            .blocks(blocks)
            .ao(&ao)
            .chunk_origin(position.origin())
            .build();
        let mut water = WaterRuns::default();
        let mut data = ChunkMeshData {
            water: Vec::new(),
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
                        let cell = IVec3::new(x, y, z);
                        if let Some(height) = emitter.emit(
                            index,
                            cell,
                            id,
                            &mut data,
                            &mut scratch.mask,
                        ) {
                            water.push(cell, height);
                        }
                    }
                }
            }
        }
        data.water = water.finish(position.origin().as_vec3());
        scratch.mask.merge_into(&mut data.solid);
        scratch.last_solid_quads = data.solid.quad_count();
        scratch.last_translucent_quads = data.translucent.quad_count();
        data
    }

    /// True when uniform chunk metadata proves every face is hidden.
    fn has_nothing_visible(&self) -> bool {
        let Some(id) = self.neighborhood.center().uniform() else {
            return false;
        };
        if id == BlockId::AIR {
            return true;
        }
        let uniform = |offset| {
            self.neighborhood
                .chunk(offset)
                .and_then(voxel_chunk::Chunk::uniform)
        };
        let state = self.registry.state(id);
        if state.is_full_occluder() {
            return Face::ALL.into_iter().all(|side| {
                uniform(side.normal())
                    .is_some_and(|n| self.registry.state(n).is_full_occluder())
            });
        }
        let block = self.registry.block(state.block);
        let lowered = block.exposed_height < 1.0;
        // Baking guarantees a cube with six matching cullfaces for water and lowered models.
        block.cull_same
            && (lowered || block.view_medium == ViewMedium::Water)
            && Face::ALL
                .into_iter()
                .all(|side| uniform(side.normal()) == Some(id))
            // Only lowered models expose a strip beside a neighbour with air above it.
            && (!lowered || Face::HORIZONTAL.into_iter().all(|side| {
                uniform(side.normal() + IVec3::Y).is_some_and(|cap| cap != BlockId::AIR)
            }))
    }
}

/// Emits block faces from one chunk's world-positioned snapshot.
#[derive(TypedBuilder)]
struct FaceEmitter<'a> {
    registry: &'a BlockRegistry,
    blocks: &'a PaddedBlocks,
    ao: &'a AoSampler<'a>,
    chunk_origin: IVec3,
}

impl FaceEmitter<'_> {
    /// Appends the visible faces of block `id` (at flat padded index
    /// `index`, chunk cell `cell`) to `data`, or records full faces with
    /// uniform AO in `mask` for merging.
    fn emit(
        &self,
        index: usize,
        cell: IVec3,
        id: BlockId,
        data: &mut ChunkMeshData,
        mask: &mut FaceMask,
    ) -> Option<f32> {
        let state = self.registry.state(id);
        let block = self.registry.block(state.block);
        let translucent = state.layer == Layer::Translucent;
        let origin = cell.as_vec3();
        let height = self.surface_height(index, block.exposed_height);
        state.for_each_face_group(self.chunk_origin + cell, |faces| {
            for face in faces {
                let mut bottom = 0.0;
                if let Some(side) = face.cull {
                    let neighbor_index = index.wrapping_add_signed(
                        PaddedBlocks::offset(side.normal()),
                    );
                    let neighbor =
                        self.registry.state(self.blocks.at(neighbor_index));
                    if neighbor
                        .occludes
                        .get(side.opposite().index())
                        .copied()
                        .unwrap_or(false)
                    {
                        continue;
                    }
                    if block.cull_same && neighbor.block == state.block {
                        // Only the taller cell can have an exposed strip on a shared side.
                        if height <= block.exposed_height
                            || matches!(side, Face::Up | Face::Down)
                        {
                            continue;
                        }
                        bottom = self.surface_height(
                            neighbor_index,
                            block.exposed_height,
                        );
                        if bottom >= height {
                            continue;
                        }
                    }
                }
                let levels = face.ao_face.map_or([3; 4], |side| {
                    self.ao.levels(index, side, &face.corners)
                });
                // Merging keeps shading exact only when all corners match;
                // translucent faces stay single so each sorts by its own
                // centre.
                let [l0, l1, l2, l3] = levels;
                if let Some(tile) = state.merge_tile(face)
                    && !translucent
                    && l0 == l1
                    && l1 == l2
                    && l2 == l3
                {
                    mask.insert(cell, tile, l0);
                    continue;
                }
                if translucent {
                    data.translucent.push_translucent_face(
                        origin,
                        face,
                        levels,
                        bottom..height,
                        block.view_medium,
                    );
                } else {
                    data.solid.push_face(origin, face, levels);
                }
            }
        });
        (block.view_medium == ViewMedium::Water).then_some(height)
    }

    /// Samples the cell above only for models that lower their exposed surface.
    fn surface_height(&self, index: usize, exposed_height: f32) -> f32 {
        if exposed_height < 1.0
            && self
                .blocks
                .at(index.wrapping_add_signed(PaddedBlocks::offset(IVec3::Y)))
                == BlockId::AIR
        {
            exposed_height
        } else {
            1.0
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, HashMap};
    use std::sync::Arc;

    use glam::{IVec3, Vec3};
    use voxel_block::{
        BlockDataFile, BlockId, BlockRegistry, BlockStateFile, FromJson,
        ModelFile, RegistryBuilder, ResourceLocation, TextureRef, TextureTable,
    };
    use voxel_chunk::{Chunk, ChunkNeighborhood, LocalPos};

    use super::*;
    use crate::ChunkMeshData;

    /// Six-face box from the origin to `(16, to_y, 16)` using `#all`,
    /// culled on every side except `up` when `open_top`.
    fn box_model(to_y: u8, open_top: bool) -> String {
        let face = |side: &str| {
            let cull = if open_top && side == "up" {
                String::new()
            } else {
                format!(r#","cullface":"{side}""#)
            };
            format!(r##""{side}":{{"texture":"#all"{cull}}}"##)
        };
        let faces: Vec<String> =
            ["up", "down", "north", "south", "east", "west"]
                .into_iter()
                .map(face)
                .collect();
        format!(
            r#"{{"elements":[{{"from":[0,0,0],"to":[16,{to_y},16],"faces":{{{}}}}}]}}"#,
            faces.join(",")
        )
    }

    const COLUMN: &str = r##"{"elements":[{"from":[0,0,0],"to":[16,16,16],"faces":{
        "up":{"texture":"#end","cullface":"up"},"down":{"texture":"#end","cullface":"down"},
        "north":{"texture":"#side","cullface":"north"},"south":{"texture":"#side","cullface":"south"},
        "east":{"texture":"#side","cullface":"east"},"west":{"texture":"#side","cullface":"west"}}}]}"##;

    const LOG: &str = r#"{"variants":{
        "axis=y":{"model":"block/log"},
        "axis=x":{"model":"block/log","x":90,"y":90},
        "axis=z":{"model":"block/log","x":90}}}"#;

    /// Content files for the test registry.
    #[derive(Default)]
    struct Files {
        states: BTreeMap<ResourceLocation, BlockStateFile>,
        data: BTreeMap<ResourceLocation, BlockDataFile>,
        models: HashMap<ResourceLocation, ModelFile>,
    }

    impl Files {
        /// Adds a model.
        fn model(&mut self, id: &str, src: &str) {
            self.models.insert(
                id.parse().unwrap(),
                ModelFile::from_json(src).unwrap(),
            );
        }

        /// Adds a block with its blockstate and data JSON.
        fn block(&mut self, name: &str, states: &str, data: &str) {
            self.states.insert(
                name.parse().unwrap(),
                BlockStateFile::from_json(states).unwrap(),
            );
            self.data.insert(
                name.parse().unwrap(),
                BlockDataFile::from_json(data).unwrap(),
            );
        }

        /// A single-model block using `parent` with `#all` bound to
        /// `texture`.
        fn simple(
            &mut self,
            name: &str,
            parent: &str,
            texture: &str,
            data: &str,
        ) {
            self.model(
                &format!("block/{name}"),
                &format!(
                    r#"{{"parent":"{parent}","textures":{{"all":"block/{texture}"}}}}"#
                ),
            );
            self.block(
                name,
                &format!(r#"{{"variants":{{"":{{"model":"block/{name}"}}}}}}"#),
                data,
            );
        }
    }

    /// Registry with glass, leaves, stone, a translucent stone-textured
    /// block, a slab and an axis-rotatable log.
    fn registry() -> BlockRegistry {
        let mut f = Files::default();
        f.model("base/cube", &box_model(16, false));
        f.model("base/slab", &box_model(8, true));
        f.model("base/column", COLUMN);
        f.model(
            "block/log",
            r#"{"parent":"base/column","textures":{"end":"block/leaves","side":"block/stone"}}"#,
        );
        let solid = |layer: &str, extra: &str| {
            format!(r#"{{"solid":true,"render_layer":"{layer}"{extra}}}"#)
        };
        f.simple(
            "glass",
            "base/cube",
            "glass",
            &solid("translucent", r#","cull_same":true"#),
        );
        // Use the shipped liquid settings under another id to exercise content-driven rendering.
        f.simple(
            "liquid",
            "base/cube",
            "glass",
            include_str!(
                "../../../assets/content/data/horizon/block/water.json"
            ),
        );
        for (name, cull_same) in
            [("full_water", true), ("unculled_water", false)]
        {
            f.simple(
                name,
                "base/cube",
                "glass",
                &format!(r#"{{"solid":false,"render_layer":"translucent","view_medium":"water","cull_same":{cull_same},"surface_drop":0}}"#),
            );
        }
        f.simple("leaves", "base/cube", "leaves", &solid("cutout", ""));
        f.simple("stone", "base/cube", "stone", &solid("opaque", ""));
        // Same texture as stone, so only the render layer differs.
        f.simple("tinted", "base/cube", "stone", &solid("translucent", ""));
        f.simple(
            "slab",
            "base/slab",
            "stone",
            &solid("opaque", r#","cull_same":true"#),
        );
        f.block(
            "log",
            LOG,
            r#"{"properties":{"axis":["y","x","z"]},"solid":true,"render_layer":"opaque"}"#,
        );
        let still = |layer| TextureRef { base_layer: layer };
        let tex = |name: &str| name.parse::<ResourceLocation>().unwrap();
        let textures = TextureTable(HashMap::from([
            (tex("block/stone"), still(0)),
            (tex("block/leaves"), still(1)),
            (tex("block/glass"), TextureRef { base_layer: 3 }),
        ]));
        RegistryBuilder::builder()
            .states(&f.states)
            .data(&f.data)
            .models(&f.models)
            .textures(&textures)
            .tags(&BTreeMap::new())
            .build()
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

    /// World coordinates choose repeatable weights independently for each declared part.
    #[test]
    fn weighted_parts_use_world_position_and_part_index() {
        let mut f = Files::default();
        let data = r#"{"solid":true,"render_layer":"opaque"}"#;
        for (name, texture) in [("a", "stone"), ("b", "leaves")] {
            f.model(name, &format!(r#"{{"elements":[{{"from":[2,0,2],"to":[14,16,14],"faces":{{"up":{{"texture":"block/{texture}"}}}}}}]}}"#));
        }
        f.model("top", r#"{"elements":[{"from":[0,0,0],"to":[16,16,16],"faces":{"up":{"texture":"block/stone"}}}]}"#);
        f.block("overlap", r#"{"multipart":[{"apply":{"model":"top"}},{"apply":{"model":"top"}}]}"#, data);
        let choices = r#"[{"model":"a","weight":1},{"model":"b","weight":3}]"#;
        f.block("choice", &format!(r#"{{"multipart":[{{"apply":{choices}}},{{"apply":{choices}}}]}}"#), data);
        let textures = TextureTable(HashMap::from([
            ("block/stone".parse().unwrap(), TextureRef { base_layer: 0 }),
            (
                "block/leaves".parse().unwrap(),
                TextureRef { base_layer: 1 },
            ),
        ]));
        let r = RegistryBuilder::builder()
            .states(&f.states)
            .data(&f.data)
            .models(&f.models)
            .textures(&textures)
            .tags(&BTreeMap::new())
            .build()
            .build()
            .unwrap();
        // A greedy mask has one slot per side. Both authored faces must survive.
        assert_eq!(
            mesh(&r, &[([4, 1, 6], id(&r, "overlap"))])
                .solid
                .quad_count(),
            2
        );
        let block = id(&r, "choice");
        let cells = (0..32).map(|x| ([x, 3, 5], block)).collect::<Vec<_>>();
        let hood = ChunkNeighborhood::new(Arc::new(chunk_with(&cells)));
        let build = |x| {
            let mut scratch = MeshScratch::new();
            let mesh = ChunkMesher {
                registry: &r,
                neighborhood: &hood,
                scratch: &mut scratch,
            }
            .build_at(ChunkPos(IVec3::new(x, -1, 2)));
            assert_eq!(mesh.solid.quad_count(), 64);
            mesh.solid
                .uv1
                .as_chunks::<4>()
                .0
                .iter()
                .map(|uv| uv[0][0] > 0.5)
                .collect::<Vec<_>>()
        };
        let west = build(-1);
        assert_eq!(west, build(-1));
        assert_ne!(west, build(0));
        assert!(
            west.as_chunks::<2>()
                .0
                .iter()
                .any(|pair| pair[0] != pair[1])
        );
        let common = west.iter().filter(|&&layer| layer).count();
        assert!(
            (32..64).contains(&common),
            "heavy visual frequency: {common}/64"
        );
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
            // 10 visible faces; the four 2-cell sides merge.
            6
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
        // Translucent faces are never merged, so each keeps its own centre
        // for back-to-front sorting.
        assert_eq!(m.translucent.quad_count(), 10);
        assert_eq!(m.solid.quad_count(), 0);
    }

    /// Only the water interface is visible from inside a blended volume with the same texture.
    #[test]
    fn water_and_glass_share_texture_but_only_water_draws_its_back() {
        let registry = registry();
        for (name, water) in [("liquid", true), ("glass", false)] {
            let mesh = mesh(&registry, &[([1, 1, 1], id(&registry, name))]);
            assert_eq!(mesh.translucent.quad_count(), 6);
            assert!(
                mesh.translucent
                    .uv1
                    .iter()
                    .all(|uv| uv[1].is_sign_negative() == water)
            );
        }
    }

    /// Air lowers the outer surface and its side walls; adjacent water keeps a closed volume.
    #[test]
    fn exposed_liquid_changes_geometry_and_sort_centers() {
        let r = registry();
        let water = id(&r, "liquid");
        let m = mesh(
            &r,
            &[([1, 0, 1], water), ([1, 1, 1], water), ([2, 1, 1], water)],
        );
        let b = &m.translucent;
        assert_eq!(b.quad_count(), 14);
        assert!(b.quad_centers.contains(&Vec3::new(1.5, 1.875, 1.5)));
        assert!(b.quad_centers.contains(&Vec3::new(2.5, 1.875, 1.5)));
        assert!(b.quad_centers.contains(&Vec3::new(1.0, 1.4375, 1.5)));
        assert!(b.quad_centers.contains(&Vec3::new(1.0, 0.5, 1.5)));
        assert!(b.quad_centers.contains(&Vec3::new(2.5, 1.0, 1.5)));
        let (quads, tail) = b.positions.as_chunks::<4>();
        assert!(tail.is_empty());
        for (quad, center) in quads.iter().zip(&b.quad_centers) {
            assert!(quad.iter().all(|p| p[1] <= 1.875));
            let sum: Vec3 = quad.iter().copied().map(Vec3::from_array).sum();
            assert!(center.abs_diff_eq(sum / 4.0, 1e-6));
        }
    }

    /// Only water contributes optical length; equal columns merge without filling the air gap.
    #[test]
    fn water_boxes_preserve_lowered_surfaces_and_dry_intervals() {
        let r = registry();
        let water = id(&r, "liquid");
        let glass = id(&r, "glass");
        let mut cells = vec![];
        for x in [2, 3, 5, 6] {
            for z in 1..3 {
                for y in 3..5 {
                    cells.push(([x, y, z], water));
                }
            }
        }
        cells.push(([4, 3, 1], glass));
        let boxes = mesh(&r, &cells).water;
        assert_eq!(
            boxes,
            [2.0, 5.0].map(|x| Aabb {
                min: Vec3::new(x, 3.0, 1.0),
                max: Vec3::new(x + 2.0, 4.875, 3.0),
            })
        );
    }

    /// A taller cell owns only the exposed band, even when the adjacent cap is in a diagonal chunk.
    #[test]
    fn liquid_height_step_reads_horizontal_and_vertical_chunk_neighbors() {
        let r = registry();
        let water = id(&r, "liquid");
        let stone = id(&r, "stone");
        let mut hood = ChunkNeighborhood::new(Arc::new(chunk_with(&[(
            [31, 31, 5],
            water,
        )])));
        hood.insert(IVec3::X, Arc::new(chunk_with(&[([0, 31, 5], water)])));
        // Stone keeps the water full and retains its solid underside over the water.
        let cap = Arc::new(chunk_with(&[([31, 0, 5], stone)]));
        hood.insert(IVec3::Y, Arc::clone(&cap));
        let b = mesh_hood(&r, &hood).translucent;
        let seam = b
            .quad_centers
            .iter()
            .position(|&c| c == Vec3::new(32.0, 31.9375, 5.5))
            .unwrap();
        assert!(near(b.normals[seam * 4], [1.0, 0.0, 0.0]));
        let band = seam * 4..seam * 4 + 4;
        let positions = &b.positions[band.clone()];
        assert_eq!(
            positions
                .iter()
                .filter(|p| (p[1] - 31.875).abs() < 1e-6)
                .count(),
            2
        );
        assert_eq!(
            positions
                .iter()
                .filter(|p| (p[1] - 32.0).abs() < 1e-6)
                .count(),
            2
        );
        // Only the top two texel rows belong on the exposed side band.
        for (p, uv) in positions.iter().zip(&b.uv0[band]) {
            assert!((uv[1] - (32.0 - p[1])).abs() < 1e-6);
        }
        assert!(b.quad_centers.contains(&Vec3::new(31.0, 31.5, 5.5)));
        assert!(b.normals.iter().all(|n| !near(*n, [0.0, 1.0, 0.0])));

        let mut cap_hood = ChunkNeighborhood::new(cap);
        cap_hood.insert(
            IVec3::NEG_Y,
            Arc::new(chunk_with(&[([31, 31, 5], water)])),
        );
        assert!(
            mesh_hood(&r, &cap_hood)
                .solid
                .normals
                .contains(&[0.0, -1.0, 0.0])
        );

        hood.insert(
            IVec3::X + IVec3::Y,
            Arc::new(chunk_with(&[([0, 0, 5], water)])),
        );
        let capped = mesh_hood(&r, &hood).translucent;
        assert!(capped.normals.iter().all(|n| !near(*n, [1.0, 0.0, 0.0])));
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
        // Each 32x32 side of the shell merges into one quad.
        assert_eq!(mesh_hood(&r, &hood).solid.quad_count(), 6);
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

    /// Cover the six shell faces and the four columns above the horizontal shell.
    fn buried_uniform(id: BlockId) -> ChunkNeighborhood {
        let chunk = Arc::new(Chunk::Uniform(id));
        let mut hood = ChunkNeighborhood::new(Arc::clone(&chunk));
        for side in Face::ALL {
            hood.insert(side.normal(), Arc::clone(&chunk));
        }
        for side in Face::HORIZONTAL {
            hood.insert(side.normal() + IVec3::Y, Arc::clone(&chunk));
        }
        hood
    }

    /// Enclosed water needs only one box; full-height cells also ignore air above adjacent chunks.
    #[test]
    fn buried_uniform_liquid_skips_materialization() {
        let r = registry();
        for name in ["liquid", "full_water"] {
            let mut hood = buried_uniform(id(&r, name));
            if name == "full_water" {
                for side in Face::HORIZONTAL {
                    hood.insert(
                        side.normal() + IVec3::Y,
                        Arc::new(Chunk::Uniform(BlockId::AIR)),
                    );
                }
            }
            let mut scratch = MeshScratch::new();
            let mesh = ChunkMesher {
                registry: &r,
                neighborhood: &hood,
                scratch: &mut scratch,
            }
            .build_at(ChunkPos(IVec3::new(-1, 1, 2)));
            assert!(mesh.is_empty(), "{name}");
            assert_eq!(
                mesh.water,
                [Aabb {
                    min: Vec3::new(-32.0, 32.0, 64.0),
                    max: Vec3::new(0.0, 64.0, 96.0),
                }],
                "{name}"
            );
            assert_eq!(scratch.padded.get(0, 0, 0), BlockId::AIR, "{name}");
        }
    }

    /// Full water with same-block culling disabled must still mesh its interior faces.
    #[test]
    fn buried_unculled_water_requires_meshing() {
        let r = registry();
        let hood = buried_uniform(id(&r, "unculled_water"));
        let mut scratch = MeshScratch::new();
        let mesher = ChunkMesher {
            registry: &r,
            neighborhood: &hood,
            scratch: &mut scratch,
        };
        assert!(!mesher.has_nothing_visible());
    }

    /// A slab still draws its uncullable top in every cell of an enclosed chunk.
    #[test]
    fn buried_uniform_cull_same_slab_keeps_interior_faces() {
        let r = registry();
        let hood = buried_uniform(id(&r, "slab"));
        assert_eq!(mesh_hood(&r, &hood).solid.quad_count(), Chunk::VOLUME);
    }

    /// Each upper diagonal can expose a single side strip along the top chunk edge.
    #[test]
    fn buried_uniform_liquid_draws_a_strip_below_each_diagonal_air_gap() {
        let r = registry();
        let water = id(&r, "liquid");
        for (side, gap, center) in [
            (Face::North, [5, 0, 31], [5.5, 31.9375, 0.0]),
            (Face::South, [5, 0, 0], [5.5, 31.9375, 32.0]),
            (Face::East, [0, 0, 5], [32.0, 31.9375, 5.5]),
            (Face::West, [31, 0, 5], [0.0, 31.9375, 5.5]),
        ] {
            let mut hood = buried_uniform(water);
            let [x, y, z] = gap;
            let mut cap = Chunk::Uniform(water);
            cap.set(LocalPos::new(x, y, z).unwrap(), BlockId::AIR);
            hood.insert(side.normal() + IVec3::Y, Arc::new(cap));
            let b = mesh_hood(&r, &hood).translucent;
            assert_eq!(b.quad_centers, [Vec3::from_array(center)], "{side:?}");
            assert_eq!(b.normals, [side.normal().as_vec3().to_array(); 4]);
        }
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

    /// Area of quad `q`: the lengths of its two edges from corner 0.
    fn quad_area(b: &MeshBuffers, q: usize) -> f32 {
        let p = |i: usize| Vec3::from(b.positions[q * 4 + i]);
        (p(1) - p(0)).length() * (p(3) - p(0)).length()
    }

    /// A full 32x32 layer merges each side into one quad tiling 32 times.
    #[test]
    fn flat_layer_merges_into_six_quads() {
        let r = registry();
        let s = id(&r, "stone");
        let layer: Vec<_> = (0..32)
            .flat_map(|x| (0..32).map(move |z| ([x, 0, z], s)))
            .collect();
        let m = mesh(&r, &layer);
        assert_eq!(m.solid.quad_count(), 6);
        let top = (0..6)
            .find(|q| near(m.solid.normals[q * 4], [0., 1., 0.]))
            .unwrap();
        let max = m.solid.uv0[top * 4..top * 4 + 4]
            .iter()
            .fold(0.0f32, |a, uv| a.max(uv[0]).max(uv[1]));
        assert!((max - 32.0).abs() < 1e-6, "{max}");
    }

    /// Faces with shaded corners keep their own quad and AO values.
    #[test]
    fn non_uniform_ao_faces_stay_single() {
        let r = registry();
        let s = id(&r, "stone");
        // A 5x5 floor with one block on top darkens the floor around it.
        let mut cells: Vec<_> = (0..5)
            .flat_map(|x| (0..5).map(move |z| ([x, 0, z], s)))
            .collect();
        cells.push(([2, 1, 2], s));
        let b = mesh(&r, &cells).solid;
        let shaded: Vec<usize> = (0..b.quad_count())
            .filter(|q| {
                let ao = &b.uv1[q * 4..q * 4 + 4];
                ao.iter().any(|v| (v[1] - ao[0][1]).abs() > 1e-6)
            })
            .collect();
        assert!(shaded.len() >= 8, "{}", shaded.len());
        assert!(
            shaded
                .iter()
                .all(|q| (quad_area(&b, *q) - 1.0).abs() < 1e-6)
        );
    }

    /// Faces of different render layers stay apart even with equal
    /// textures.
    #[test]
    fn translucent_and_solid_never_merge() {
        let r = registry();
        let m = mesh(
            &r,
            &[([1, 1, 1], id(&r, "stone")), ([1, 1, 2], id(&r, "tinted"))],
        );
        // Stone shows all six faces (tinted does not hide its south
        // face); tinted loses its north face to the stone.
        assert_eq!(m.solid.quad_count(), 6);
        assert_eq!(m.translucent.quad_count(), 5);
        assert_eq!(
            m.translucent.quad_centers.len(),
            m.translucent.quad_count()
        );
    }

    /// Merging neither drops nor duplicates faces on random terrain.
    #[test]
    fn merged_area_matches_visible_faces() {
        let r = registry();
        let s = id(&r, "stone");
        // Fixed-seed LCG fills about half the chunk with stone.
        let mut seed = 0x2545_f491_u32;
        let mut solid = vec![false; 32 * 32 * 32];
        for cell in &mut solid {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            *cell = seed >> 31 == 1;
        }
        let at = |p: IVec3| {
            (p.cmpge(IVec3::ZERO).all() && p.cmplt(IVec3::splat(32)).all())
                && solid[usize::try_from(p.x + p.y * 32 + p.z * 1024).unwrap()]
        };
        let mut cells = Vec::new();
        let mut visible = 0;
        for z in 0..32 {
            for y in 0..32 {
                for x in 0..32 {
                    let p = IVec3::new(x, y, z);
                    if !at(p) {
                        continue;
                    }
                    cells.push((p.as_uvec3().to_array(), s));
                    visible += voxel_block::Face::ALL
                        .iter()
                        .filter(|f| !at(p + f.normal()))
                        .count();
                }
            }
        }
        let b = mesh(&r, &cells).solid;
        let area: f32 = (0..b.quad_count()).map(|q| quad_area(&b, q)).sum();
        assert!((area - visible as f32).abs() < 1e-3, "{area} vs {visible}");
        assert!(b.quad_count() < visible);
    }

    /// Logs lying along x merge their shared side faces; next to a log
    /// along z the same textures are turned, so nothing merges.
    #[test]
    fn rotated_logs_merge_only_with_same_axis() {
        let r = registry();
        let log = id(&r, "log");
        let x = r.with_property(log, "axis", "x").unwrap();
        let z = r.with_property(log, "axis", "z").unwrap();
        let quads =
            |cells: &[([u32; 3], BlockId)]| mesh(&r, cells).solid.quad_count();
        assert_eq!(quads(&[([1, 1, 1], x), ([2, 1, 1], x)]), 6);
        assert_eq!(quads(&[([1, 1, 1], x), ([2, 1, 1], z)]), 10);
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
