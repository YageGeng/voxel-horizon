//! Builds chunk meshes from neighbourhood snapshots on worker threads.

use std::cell::RefCell;

use glam::{IVec3, Vec3};
use typed_builder::TypedBuilder;
use voxel_block::{
    Aabb, BiomeTint, BlockId, BlockRegistry, Face, Layer, ViewMedium,
};
use voxel_chunk::{
    BiomeTile, ChunkNeighborhood, ChunkPos, PaddedBlocks, SkyNeighborhood,
};

use crate::ao::AoSampler;
use crate::fluid::FluidSurface;
use crate::greedy::FaceMask;
use crate::light::{LightVolume, SkyLight, SkyScratch};
use crate::water::{WaterRuns, WaterVolume};
use crate::{ChunkMeshData, LightLevels, MeshBuffers};

/// Reusable per-thread working memory for meshing.
#[derive(Debug, TypedBuilder)]
#[builder(
    field_defaults(default, setter(skip)),
    builder_method(vis = ""),
    builder_type(vis = "")
)]
pub struct MeshScratch {
    light: LightVolume,
    sky: SkyScratch,
    padded: PaddedBlocks,
    /// Full faces awaiting the greedy merge.
    mask: FaceMask,
    /// Quad counts of the previous build, used as capacity hints.
    last_solid_quads: usize,
    last_cutout_quads: usize,
    last_translucent_quads: usize,
    last_plants: usize,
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
        Self::builder().build()
    }

    /// Runs `f` with the calling thread's scratch.
    pub fn with_thread_local<R>(f: impl FnOnce(&mut MeshScratch) -> R) -> R {
        SCRATCH.with(|scratch| f(&mut scratch.borrow_mut()))
    }
}

impl Default for MeshScratch {
    /// Creates the same reusable buffers as an explicit worker scratch.
    fn default() -> Self {
        Self::new()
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
        self.mesh(position, None, None)
    }

    /// Builds a world mesh with direct daylight from the complete vertical stacks around it.
    #[must_use]
    pub fn build_with_sky(
        self,
        position: ChunkPos,
        sky: &SkyNeighborhood,
    ) -> ChunkMeshData {
        self.mesh(position, Some(sky), None)
    }

    /// Captures object lighting during the same propagation pass as terrain surface lighting.
    pub fn build_with_cell_lights(
        self,
        position: ChunkPos,
        sky: &SkyNeighborhood,
        lights: &mut crate::CellLights,
    ) -> ChunkMeshData {
        self.mesh(position, Some(sky), Some(lights))
    }

    /// Standalone previews without a world column snapshot retain full environmental lighting.
    fn mesh(
        self,
        position: ChunkPos,
        sky: Option<&SkyNeighborhood>,
        cells: Option<&mut crate::CellLights>,
    ) -> ChunkMeshData {
        let buried = self.has_nothing_visible();
        let center = self.neighborhood.center().uniform();
        let registry = self.registry;
        let buried_water = buried
            && center.is_some_and(|id| {
                registry.block_of(id).view_medium == ViewMedium::Water
            });
        if buried && !buried_water && cells.is_none() {
            return ChunkMeshData::default();
        }
        let scratch = self.scratch;
        let light = scratch.light.rebuild(self.neighborhood, registry);
        let sky = sky.map_or(SkyLight::Uniform(15), |sky| {
            scratch.sky.rebuild_sky(
                self.neighborhood,
                registry,
                sky,
                position.origin().y,
            )
        });
        if let Some(cells) = cells {
            *cells = crate::CellLights::capture(sky, light);
            if buried && !buried_water {
                return ChunkMeshData::default();
            }
        }
        let water_light = |cell| {
            LightLevels::new(
                sky.level(cell),
                light.map_or(0, |l| l.face_level(cell, None, 0)),
            )
        };
        if buried_water {
            let origin = position.origin().as_vec3();
            let mut data = ChunkMeshData::default();
            if let SkyLight::Uniform(s) = sky
                && light.is_none()
            {
                data.water.push(WaterVolume {
                    bounds: Aabb {
                        min: origin,
                        max: origin
                            + Vec3::splat(voxel_chunk::Chunk::SIZE as f32),
                    },
                    light: LightLevels::new(s, 0),
                });
            } else {
                // Even invisible ocean interiors can receive light across chunk boundaries.
                let mut runs = WaterRuns::default();
                for y in 0..32 {
                    for z in 0..32 {
                        for x in 0..32 {
                            let cell = IVec3::new(x, y, z);
                            runs.push(cell, 1., water_light(cell));
                        }
                    }
                }
                data.water = runs.finish(origin);
            }
            return data;
        }
        self.neighborhood.materialize(&mut scratch.padded);
        scratch.mask.begin();
        let blocks = &scratch.padded;
        let ao = AoSampler { registry, blocks };
        let emitter = FaceEmitter::builder()
            .registry(registry)
            .blocks(blocks)
            .biomes(self.neighborhood.biomes.as_deref())
            .ao(&ao)
            .light(light)
            .sky(sky)
            .chunk_origin(position.origin())
            .build();
        let mut water = WaterRuns::default();
        let mut data = ChunkMeshData::builder()
            .plants(Vec::with_capacity(scratch.last_plants))
            .solid(MeshBuffers::with_quad_capacity(scratch.last_solid_quads))
            .cutout(MeshBuffers::with_quad_capacity(scratch.last_cutout_quads))
            .translucent(MeshBuffers::with_quad_capacity(
                scratch.last_translucent_quads,
            ))
            .build();
        // Iterate decorations directly. Do not probe the sparse list for every solid voxel.
        if let Some(visuals) = self.neighborhood.center().visuals() {
            for (slot, plant) in visuals.entries() {
                let cell = voxel_chunk::LocalPos::from_index(usize::from(slot))
                    .expect("validated overlay")
                    .as_ivec3();
                // Share visibility with picking so a stale snapshot row cannot hide a solid host.
                if let Some(index) = PaddedBlocks::index(cell.x, cell.y, cell.z)
                    && registry
                        .visible_overlay(
                            registry.state(blocks.at(index)),
                            || Some(plant),
                        )
                        .is_some()
                {
                    emitter.emit(
                        index,
                        cell,
                        plant,
                        &mut data,
                        &mut scratch.mask,
                    );
                }
            }
        }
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
                            water.push(cell, height, water_light(cell));
                        }
                    }
                }
            }
        }
        data.water = water.finish(position.origin().as_vec3());
        scratch.mask.merge_into(&mut data.solid, &mut data.cutout);
        scratch.last_plants = data.plants.len();
        scratch.last_solid_quads = data.solid.quad_count();
        scratch.last_cutout_quads = data.cutout.quad_count();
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
    #[builder(default)]
    biomes: Option<&'a BiomeTile>,
    ao: &'a AoSampler<'a>,
    #[builder(default)]
    light: Option<&'a LightVolume>,
    sky: SkyLight<'a>,
    chunk_origin: IVec3,
}

impl FaceEmitter<'_> {
    /// Record same-height neighbours in west/east/north/south then NW/NE/SW/SE
    /// order. Both sides of a chunk boundary consult the same immutable halo.
    /// Only direct neighbours can connect a diagonal at a concave corner.
    fn biome_neighbors(
        &self,
        index: usize,
        id: BlockId,
        role: BiomeTint,
    ) -> u8 {
        let eligible = |delta: IVec3| {
            let at = index.wrapping_add_signed(PaddedBlocks::offset(delta));
            if !self.registry.same_block(id, self.blocks.at(at)) {
                return false;
            }
            if role == BiomeTint::Foliage {
                return true;
            }
            let above = self
                .blocks
                .at(at.wrapping_add_signed(PaddedBlocks::offset(IVec3::Y)));
            above == BlockId::AIR || self.registry.state(above).plant.is_some()
        };
        if role == BiomeTint::Turf && !eligible(IVec3::ZERO) {
            return 0;
        }
        let mut mask = 0;
        for (bit, offset) in [IVec3::NEG_X, IVec3::X, IVec3::NEG_Z, IVec3::Z]
            .into_iter()
            .enumerate()
        {
            mask |= u8::from(eligible(offset)) << bit;
        }
        for i in 0..4 {
            let x = i & 1;
            let z = i >> 1;
            if mask & ((1 << x) | (4 << z)) != 0
                && eligible(IVec3::new(2 * x - 1, 0, 2 * z - 1))
            {
                mask |= 16 << i;
            }
        }
        mask
    }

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
        if state.fluid.is_some() {
            return Some(self.emit_fluid(index, cell, id, data));
        }
        let block = self.registry.block(state.block);
        let emission = self.registry.emissions().level(id);
        if let Some(plant) = state.plant {
            // The padded snapshot includes the top cell of the lower chunk.
            let variants = plant.variants(|| {
                let below = index
                    .wrapping_add_signed(PaddedBlocks::offset(IVec3::NEG_Y));
                self.registry.state(self.blocks.at(below)).snow_cover
            });
            data.plants.push(crate::PlantInstance::new(
                cell,
                self.chunk_origin + cell,
                plant,
                variants,
                (self.light_bits(cell, None, emission) >> 2) as u8,
            ));
            return None;
        }
        let translucent = state.layer == Layer::Translucent;
        // Cutout faces need alpha testing; keeping them apart lets opaque terrain skip `discard`.
        let cutout = state.layer == Layer::Cutout;
        let origin = cell.as_vec3();
        let mut neighbors = None;
        let surface = crate::CellSurface::new(self.registry, state, |delta| {
            self.blocks
                .at(index.wrapping_add_signed(PaddedBlocks::offset(delta)))
        });
        state.for_each_face_group(self.chunk_origin + cell, |faces| {
            for face in faces {
                let Some(height) =
                    surface.span(face.cull).bounds(block.exposed_height)
                else {
                    continue;
                };
                let ao = face.ao_face.map_or([3; 4], |side| {
                    self.ao.levels(index, side, &face.corners)
                });
                let light_bits = self.light_bits(cell, face.boundary, emission);
                let levels = ao.map(|corner| light_bits | u16::from(corner));
                // Only gridded eligible faces can lend the low X bits. Skip
                // the mask inside a uniform biome so greedy faces stay merged.
                // With no tile, preserve every seam for late palette updates.
                let blend = match block.biome_blend {
                    Some(role @ (BiomeTint::Turf | BiomeTint::Foliage))
                        if (role == BiomeTint::Foliage
                            || face.boundary == Some(Face::Up))
                            && self.registry.paint(face.paint).biome
                                == Some(role)
                            && face
                                .corners
                                .iter()
                                .all(|p| p.x.fract().abs() < f32::EPSILON) =>
                    {
                        *neighbors.get_or_insert_with(|| {
                            if self.biomes.is_some_and(|tile| {
                                tile.uniform_around(cell.x, cell.z)
                            }) {
                                0
                            } else {
                                self.biome_neighbors(index, id, role)
                            }
                        })
                    },
                    _ => 0,
                };
                // Merging keeps shading exact only when all corners match;
                // translucent faces stay single so each sorts by its own
                // centre.
                let [l0, l1, l2, l3] = levels;
                if let Some(mut tile) = state.merge_tile(face)
                    && !translucent
                    && tile.layer <= FaceMask::MAX_LAYER
                    && l0 == l1
                    && l1 == l2
                    && l2 == l3
                {
                    tile.neighbors = blend;
                    mask.insert(cell, tile, l0, cutout);
                    continue;
                }
                if translucent {
                    data.translucent.push_translucent_face(
                        origin,
                        face,
                        levels,
                        height,
                        block.view_medium,
                    );
                } else if cutout {
                    data.cutout.push_face(origin, face, levels, blend);
                } else {
                    data.solid.push_face(origin, face, levels, blend);
                }
            }
        });
        (block.view_medium == ViewMedium::Water).then_some(surface.height())
    }

    /// Packed light of a face on `boundary` of `cell`, above its two AO bits.
    fn light_bits(
        &self,
        cell: IVec3,
        boundary: Option<Face>,
        emission: u8,
    ) -> u16 {
        let block_level = self.light.map_or(emission, |light| {
            light.face_level(cell, boundary, emission)
        });
        let sky_level = self
            .sky
            .level(cell + boundary.map_or(IVec3::ZERO, Face::normal));
        // Keep full daylight encoded as zero so standalone and outdoor vertices retain their old values.
        u16::from(u8::from(LightLevels::new(sky_level, block_level))) << 2
    }

    /// Draws the fluid state `id` like vanilla `LiquidBlockRenderer` and returns its own
    /// height, which bounds its optical volume.
    // Kept out of `emit`, whose solid-block path is hot: inlined, this rarely taken branch
    // slowed meshing chunks without water by about 5%.
    #[inline(never)]
    fn emit_fluid(
        &self,
        index: usize,
        cell: IVec3,
        id: BlockId,
        data: &mut ChunkMeshData,
    ) -> f32 {
        let sample = |delta| {
            self.blocks
                .at(index.wrapping_add_signed(PaddedBlocks::offset(delta)))
        };
        // Share the enclosure samples with exposed faces. All sections use the same
        // world-space phase, including across negative chunk boundaries.
        let neighbors = Face::ALL.map(|side| sample(side.normal()));
        if neighbors == [id; 6] {
            return 1.0;
        }
        let at = self.chunk_origin + cell;
        let surface =
            FluidSurface::new(self.registry, id, at, neighbors, sample);
        let state = surface.state;
        let block = self.registry.block(state.block);
        let emission = self.registry.emissions().level(id);
        let origin = cell.as_vec3();
        // One candidate belongs to the receiving cell, irrespective of how
        // many exposed faces or neighboring chunks also see its falling water.
        if let Some((offset, side)) = surface.impact() {
            data.impacts.push(crate::WaterImpact {
                cell: at,
                offset,
                light: LightLevels::new(
                    self.sky.level(cell + side.normal()),
                    self.light.map_or(0, |light| {
                        light.face_level(cell, Some(side), emission)
                    }),
                ),
            });
        }
        // Read the already resolved current once per top. A buried cell or a
        // completely enclosed downpipe must not contribute surface noise.
        let mut top = None;
        let mut wall = false;
        state.for_each_face_group(at, |faces| {
            for face in faces {
                let Some(quad) = surface.quad(face, block.flow_texture) else {
                    continue;
                };
                if face.cull == Some(Face::Up) {
                    // Keep a visible still top distinct from a missing top.
                    top = Some(quad.slope());
                } else if face.cull != Some(Face::Down) {
                    wall = true;
                }
                // Water carries a current weight instead of corner ambient occlusion.
                let light = self.light_bits(cell, face.boundary, emission);
                data.translucent.push_fluid_face(origin, quad, face, light);
            }
        });
        if block.view_medium == ViewMedium::Water
            && let Some(flow) = surface.flow(top, wall)
        {
            data.flows.push(flow);
        }
        surface.height()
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
        f.model(
            "base/upper_slab",
            &box_model(16, false).replace("[0,0,0]", "[0,8,0]"),
        );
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
        // Water's lowered cube before fluids, which non-fluid blocks still use.
        f.simple(
            "lowered",
            "base/cube",
            "glass",
            r#"{"solid":false,"selectable":false,"render_layer":"translucent","cull_same":true,"view_medium":"water","surface_drop":2}"#,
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
        f.simple(
            "upper_slab",
            "base/upper_slab",
            "stone",
            &solid("opaque", ""),
        );
        f.simple("leaves", "base/cube", "leaves", &solid("cutout", ""));
        f.simple(
            "lamp",
            "base/cube",
            "stone",
            &solid("opaque", r#","light_emission":15"#),
        );
        f.simple(
            "glow_glass",
            "base/cube",
            "glass",
            &solid("translucent", r#","light_emission":15"#),
        );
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
        f.block(
            "flora",
            r#"{"variants":{"":{"model":"block/log"}},
                "plants":{"Iris":{"normal":{"first":2,"count":7,"wind":5},
                    "snow":{"first":9,"count":2,"wind":2}}}}"#,
            r#"{"solid":false,"render_layer":"cutout","properties":{"source_sprite":["Iris"]}}"#,
        );
        f.block(
            "snow",
            r#"{"snow_cover":true,"variants":{"":{"model":"block/stone"}}}"#,
            r#"{"solid":true,"render_layer":"opaque"}"#,
        );
        let still = |layer| TextureRef { base_layer: layer };
        let tex = |name: &str| name.parse::<ResourceLocation>().unwrap();
        let textures = TextureTable(HashMap::from([
            (tex("block/stone"), still(0)),
            (tex("block/leaves"), still(1)),
            (tex("block/glass"), TextureRef { base_layer: 3 }),
        ]));
        let fluids = TextureTable(HashMap::from([(
            tex("horizon:fluid/water_flow"),
            TextureRef {
                base_layer: FLOW_LAYER,
            },
        )]));
        RegistryBuilder::builder()
            .plant_shapes(&[[1, 0, 1, 10, 8, 10]; 11])
            .states(&f.states)
            .data(&f.data)
            .models(&f.models)
            .textures(&textures)
            .tags(&BTreeMap::new())
            .fluid_textures(Some(&fluids))
            .build()
            .build()
            .unwrap()
    }

    /// Fluid texture array layer of the shipped water's flow texture in the test registry.
    const FLOW_LAYER: u16 = 2;

    fn near<const N: usize>(a: [f32; N], b: [f32; N]) -> bool {
        a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-6)
    }

    /// Test-only view of mesher output as decoded vertices.
    trait Decoded {
        /// Decoded vertices, in buffer order.
        fn decoded(&self) -> impl Iterator<Item = crate::PackedVertex> + '_;
    }

    impl Decoded for MeshBuffers {
        fn decoded(&self) -> impl Iterator<Item = crate::PackedVertex> + '_ {
            self.vertices()
                .iter()
                .map(|&words| crate::PackedVertex::from(words))
        }
    }

    /// Decoded vertices of `b`, in buffer order.
    fn verts(b: &MeshBuffers) -> Vec<crate::PackedVertex> {
        b.decoded().collect()
    }

    /// Packed face code of an axial normal.
    fn face(normal: [f32; 3]) -> u8 {
        crate::PackedVertex::face_code(Vec3::from_array(normal))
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

    /// A negative-coordinate seam has the same mask from either side. A
    /// different species, height, covered top or placed turf cannot bleed in.
    #[test]
    fn biome_seams_follow_same_height_materials_across_remeshes() {
        use voxel_chunk::Biome;

        let mut files = Files::default();
        files.model(
            "base/cube",
            &box_model(16, false)
                .replace(r#""texture":"#, r#""tintindex":0,"texture":"#),
        );
        for (name, role, blend, layer) in [
            ("natural", "turf", true, "opaque"),
            ("placed", "turf", false, "opaque"),
            ("oak", "foliage", true, "cutout"),
            ("pine", "foliage", true, "cutout"),
        ] {
            files.simple(name,"base/cube","tile",&format!(
                r#"{{"solid":true,"render_layer":"{layer}","biome_tint":"{role}","biome_blend":{blend},"tints":[[80,130,55]]}}"#
            ));
        }
        let textures = TextureTable(
            [("block/tile".parse().unwrap(), TextureRef::default())].into(),
        );
        let registry = RegistryBuilder::builder()
            .states(&files.states)
            .data(&files.data)
            .models(&files.models)
            .textures(&textures)
            .tags(&BTreeMap::new())
            .build()
            .build()
            .unwrap();
        let [natural, placed, oak, pine] = ["natural", "placed", "oak", "pine"]
            .map(|name| id(&registry, name));
        let plains = Arc::new(BiomeTile {
            cells: [Biome::Plains; BiomeTile::CELLS],
        });
        let edge = |a, b, up: u32, covered| {
            let left = Arc::new(chunk_with(&[([31, 7, 11], a)]));
            let mut right = chunk_with(&[([0, 7 + up, 11], b)]);
            if covered {
                right.set(LocalPos::new(0, 8, 11).unwrap(), placed);
            }
            let right = Arc::new(right);
            let mut a_hood = ChunkNeighborhood::new(Arc::clone(&left));
            let mut b_hood = ChunkNeighborhood::new(Arc::clone(&right));
            // A uniform centre tile alone says nothing about the other side.
            a_hood.biomes = Some(Arc::clone(&plains));
            a_hood.insert(IVec3::X, right);
            b_hood.insert(IVec3::NEG_X, left);
            let mut scratch = MeshScratch::new();
            let mut build = |hood: &ChunkNeighborhood, x| {
                ChunkMesher {
                    registry: &registry,
                    neighborhood: hood,
                    scratch: &mut scratch,
                }
                .build_at(ChunkPos(IVec3::new(x, 0, -1)))
            };
            let a = build(&a_hood, -1);
            let b = build(&b_hood, 0);
            assert_eq!(build(&a_hood, -1), a);
            let mask = |data: &ChunkMeshData| {
                assert!(
                    data.solid
                        .decoded()
                        .filter(|v| v.normal() != Vec3::Y)
                        .all(|v| v.neighbors == 0)
                );
                data.solid
                    .decoded()
                    .chain(data.cutout.decoded())
                    .filter(|v| v.normal() == Vec3::Y)
                    .fold(0, |bits, v| bits | v.neighbors)
            };
            (mask(&a), mask(&b))
        };
        assert_eq!(edge(natural, natural, 0, false), (2, 1));
        assert_eq!(edge(natural, placed, 0, false), (0, 0));
        assert_eq!(edge(placed, placed, 0, false), (0, 0));
        assert_eq!(edge(natural, natural, 1, false), (0, 0));
        assert_eq!(edge(natural, natural, 0, true), (0, 0));
        assert_eq!(edge(oak, oak, 0, false), (2, 1));
        assert_eq!(edge(oak, pine, 0, false), (0, 0));
        let mut hood = ChunkNeighborhood::new(Arc::new(chunk_with(&[
            ([4, 1, 4], natural),
            ([5, 1, 4], natural),
            ([4, 1, 5], natural),
            ([5, 1, 5], natural),
        ])));
        let corner = mesh_hood(&registry, &hood);
        assert!(corner.solid.decoded().any(|v| v.neighbors == (2 | 8 | 128)));
        // Late metadata never needs a remesh for correctness. Once known,
        // uniform neighbourhoods let greedy meshing rejoin all four tiles.
        hood.biomes = Some(Arc::clone(&plains));
        let plain = mesh_hood(&registry, &hood);
        assert!(plain.solid.decoded().all(|v| v.neighbors == 0));
        assert!(plain.solid.quad_count() < corner.solid.quad_count());
        let mut mixed = (*plains).clone();
        mixed.cells[5 * BiomeTile::SIDE + 5] = Biome::Desert;
        hood.biomes = Some(Arc::new(mixed));
        assert_eq!(mesh_hood(&registry, &hood), corner);
    }

    /// A volume must not be drawn twice as both its fallback planes and its field model.
    #[test]
    fn terrain_plants_replace_the_item_mesh() {
        let registry = registry();
        let data = mesh(&registry, &[([2, 3, 4], id(&registry, "flora"))]);
        assert!(data.cutout.is_empty());
        assert!(!data.is_empty());
        assert_eq!(data.plants.len(), 1);
        assert_eq!(data.plants[0].cell.as_ivec3(), IVec3::new(2, 3, 4));
    }

    /// A changed support block across a vertical seam selects the frost group.
    /// Neighbor arrival must leave the pose and the in-world block identity alone.
    #[test]
    fn snow_variants_use_the_lower_chunk_and_world_position() {
        let r = registry();
        let iris = id(&r, "flora");
        let mut hood =
            ChunkNeighborhood::new(Arc::new(chunk_with(&[([0, 0, 7], iris)])));
        let at = |neighborhood: &ChunkNeighborhood, x: i32| {
            let mut scratch = MeshScratch::new();
            ChunkMesher {
                registry: &r,
                neighborhood,
                scratch: &mut scratch,
            }
            .build_at(ChunkPos(IVec3::new(x, 0, -9)))
            .plants[0]
        };
        let normal = at(&hood, -3);
        assert!((2..9).contains(&(normal.model & 65535)));
        assert_eq!((normal.model >> 16) & 15, 5);
        assert_eq!(normal, at(&hood, -3));
        assert!((-5..=3).any(|x| at(&hood, x) != normal));
        hood.insert(
            IVec3::NEG_Y,
            Arc::new(chunk_with(&[([0, 31, 7], id(&r, "snow"))])),
        );
        let frost = at(&hood, -3);
        assert!((9..11).contains(&(frost.model & 65535)));
        assert_eq!((frost.model >> 16) & 15, 2);
        assert_eq!(frost.lighting, normal.lighting);
    }

    /// A stepped solid hill has no scatter entry and must not materialize a worker light volume.
    #[test]
    fn solid_hill_uses_only_direct_sky() {
        use voxel_chunk::{SkyHeights, SkyScan};
        let r = registry();
        let stone = id(&r, "stone");
        let air = Chunk::Uniform(BlockId::AIR);
        let ground = Arc::new(Chunk::from_fn(|p| {
            let p = p.as_ivec3();
            if p.y < 8 + p.x.min(31 - p.x) / 4 {
                stone
            } else {
                BlockId::AIR
            }
        }));
        let mut layers = [&air; SkyScan::LAYERS];
        layers[(-ChunkPos::MIN_Y) as usize] = &ground;
        let profile = Arc::new(SkyHeights::from(&SkyScan {
            layers,
            registry: &r,
        }));
        let sky = SkyNeighborhood::from_columns(|_| Some(Arc::clone(&profile)));
        let mut hood = ChunkNeighborhood::new(Arc::clone(&ground));
        for (offset, _) in
            ChunkPos::default().neighbors().filter(|(o, _)| o.y == 0)
        {
            hood.insert(offset, Arc::clone(&ground));
        }
        let mut storage = SkyScratch::default();
        let light = storage.rebuild_sky(&hood, &r, &sky, 0);
        assert_eq!(light.level(IVec3::new(0, 8, 0)), 15);
        assert_eq!(light.level(IVec3::new(16, 8, 0)), 0);
        assert!(!matches!(light, SkyLight::Field(_)));
    }

    /// Only an opaque neighbor can omit its buried emitters; the receiving halo still sees its whole shell.
    #[test]
    fn uniform_emitter_shell_preserves_face_edge_and_corner_light() {
        let registry = registry();
        let stone = id(&registry, "stone");
        for (name, buried) in [("lamp", 0), ("glow_glass", 15)] {
            let emitter = id(&registry, name);
            let mut light = LightVolume::default();
            for offset in [IVec3::X, IVec3::new(-1, 0, -1), IVec3::ONE] {
                let boundary = IVec3::from_array(offset.to_array().map(
                    |axis| match axis {
                        1 => Chunk::SIZE,
                        -1 => -1,
                        _ => Chunk::SIZE / 2,
                    },
                ));
                let inner = boundary + offset;
                let receiver = (boundary - offset * 3).as_uvec3().to_array();
                let mut hood =
                    ChunkNeighborhood::new(Arc::new(chunk_with(&[(
                        receiver, stone,
                    )])));
                hood.insert(offset, Arc::new(Chunk::Uniform(emitter)));
                let field = light.rebuild(&hood, &registry).unwrap();
                assert_eq!(field.face_level(inner, None, 0), buried);
                assert_eq!(field.face_level(boundary, None, 0), 15);
                if name == "lamp" {
                    let mesh = mesh_hood(&registry, &hood).solid;
                    let shell = Chunk::from_fn(|p| {
                        let v = p.as_ivec3();
                        if v.min_element() == 0
                            || v.max_element() == Chunk::SIZE - 1
                        {
                            emitter
                        } else {
                            stone
                        }
                    });
                    hood.insert(offset, Arc::new(shell));
                    let reference = mesh_hood(&registry, &hood).solid;
                    assert!(mesh.decoded().any(|v| v.light >> 2 >= 1));
                    assert_eq!(mesh.vertices(), reference.vertices());
                }
            }
        }
    }

    /// A lamp behind the west boundary lights a receiving face through glass, even after reload.
    #[test]
    fn lamp_crosses_seams_and_rebuilds_from_current_sources() {
        let r = registry();
        let stone = id(&r, "stone");
        let lamp = id(&r, "lamp");
        let mut center =
            chunk_with(&[([2, 8, 8], stone), ([0, 8, 8], id(&r, "glass"))]);
        let mut west = chunk_with(&[([30, 8, 8], lamp)]);
        let level = |center: &Chunk, west: &Chunk| {
            let mut hood = ChunkNeighborhood::new(Arc::new(center.clone()));
            hood.insert(IVec3::NEG_X, Arc::new(west.clone()));
            let mesh = mesh_hood(&r, &hood).solid;
            mesh.decoded()
                .find(|v| {
                    (v.position.x - 2.0).abs() < f32::EPSILON
                        && v.face == face([-1., 0., 0.])
                })
                .map(|v| i32::from(v.light >> 2))
                .expect("receiving face")
        };
        assert_eq!(level(&center, &west), 12);
        // A full wall cuts off every detour within the lamp's range.
        for y in 0..32 {
            for z in 0..32 {
                center.set(LocalPos::new(0, y, z).unwrap(), stone);
            }
        }
        assert_eq!(level(&center, &west), 0);
        center.set(LocalPos::new(0, 8, 8).unwrap(), BlockId::AIR);
        assert_eq!(level(&center, &west), 12);
        center.set(LocalPos::new(1, 8, 12).unwrap(), lamp);
        assert_eq!(level(&center, &west), 12);
        west.set(LocalPos::new(30, 8, 8).unwrap(), BlockId::AIR);
        assert_eq!(level(&center, &west), 11);
        center.set(LocalPos::new(1, 8, 12).unwrap(), BlockId::AIR);
        assert_eq!(level(&center, &west), 0);
    }

    /// A continuous opaque slab floor blocks light both entering and leaving its sealed bottom.
    #[test]
    fn slab_floor_blocks_both_directions_and_light_passes_through_a_hole() {
        let r = registry();
        let slab = id(&r, "slab");
        let stone = id(&r, "stone");
        let lamp = id(&r, "lamp");
        for (source_y, receiver_y, normal, surface_y) in
            [(7, 10, -1.0, 10.), (10, 6, 1.0, 7.)]
        {
            let mut chunk = Chunk::from_fn(|p| {
                if p.as_ivec3().y == 8 {
                    slab
                } else {
                    BlockId::AIR
                }
            });
            chunk.set(LocalPos::new(16, source_y, 16).unwrap(), lamp);
            chunk.set(LocalPos::new(16, receiver_y, 16).unwrap(), stone);
            for open in [false, true] {
                if open {
                    chunk.set(LocalPos::new(16, 8, 16).unwrap(), BlockId::AIR);
                }
                let m = mesh_hood(
                    &r,
                    &ChunkNeighborhood::new(Arc::new(chunk.clone())),
                )
                .solid;
                let level = m
                    .decoded()
                    .find(|v| {
                        (v.position.y - surface_y).abs() < f32::EPSILON
                            && v.face == face([0., normal, 0.])
                    })
                    .map(|v| i32::from(v.light >> 2))
                    .expect("receiver face");
                assert_eq!(
                    level,
                    if open {
                        16 - source_y.abs_diff(receiver_y) as i32
                    } else {
                        0
                    }
                );
            }
        }
    }

    /// Two partial sides can close the shared plane even though neither side is a full occluder.
    #[test]
    fn complementary_slab_edges_seal_but_matching_halves_leave_a_gap() {
        let r = registry();
        let lower = id(&r, "slab");
        for (right, expected) in [(id(&r, "upper_slab"), 0), (lower, 12)] {
            let mut chunk = Chunk::from_fn(|p| match p.as_ivec3().x {
                15 => lower,
                16 => right,
                _ => BlockId::AIR,
            });
            chunk.set(LocalPos::new(14, 16, 16).unwrap(), id(&r, "lamp"));
            chunk.set(LocalPos::new(18, 16, 16).unwrap(), id(&r, "stone"));
            let m =
                mesh_hood(&r, &ChunkNeighborhood::new(Arc::new(chunk))).solid;
            let level = m
                .decoded()
                .find(|v| {
                    (v.position.x - 18.).abs() < f32::EPSILON
                        && v.face == face([-1., 0., 0.])
                })
                .map(|v| i32::from(v.light >> 2))
                .expect("receiver face");
            assert_eq!(level, expected);
        }
    }

    /// Water transmits light, keeps its signed backface flag, and a reused worker clears removed light.
    #[test]
    fn water_transmits_light_and_dark_rebuild_clears_worker_scratch() {
        let r = registry();
        let stone = id(&r, "stone");
        let water = id(&r, "liquid");
        let mut center = chunk_with(&[
            ([8, 8, 8], id(&r, "lamp")),
            ([9, 8, 8], water),
            ([10, 8, 8], stone),
        ]);
        let mut scratch = MeshScratch::new();
        for expected in [14, 0] {
            let hood = ChunkNeighborhood::new(Arc::new(center.clone()));
            let m = ChunkMesher {
                registry: &r,
                neighborhood: &hood,
                scratch: &mut scratch,
            }
            .build();
            let received = m
                .solid
                .decoded()
                .find(|v| {
                    (v.position.x - 10.).abs() < f32::EPSILON
                        && v.face == face([-1., 0., 0.])
                })
                .map(|v| i32::from(v.light >> 2))
                .expect("receiving face");
            assert_eq!(received, expected);
            assert!(m.translucent.decoded().all(|v| v.water));
            assert_eq!(
                m.translucent.decoded().any(|v| v.light >> 2 > 0),
                expected > 0
            );
            center.set(LocalPos::new(8, 8, 8).unwrap(), BlockId::AIR);
        }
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
                .decoded()
                .step_by(4)
                .map(|v| v.layer > 0)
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
        assert_eq!(m.solid.vertices().len(), 24);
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
        // Leaves hide nothing, so stone keeps all six faces; stone culls one leaf
        // face and the other five stay in their own alpha-tested buffer.
        assert_eq!(m.solid.quad_count(), 6);
        assert_eq!(m.cutout.quad_count(), 5);
    }

    /// Adjacent leaves still merge, but never with opaque faces.
    #[test]
    fn cutout_faces_merge_only_with_cutout() {
        let r = registry();
        let leaves = id(&r, "leaves");
        let m = mesh(
            &r,
            &[
                ([1, 1, 1], leaves),
                ([2, 1, 1], leaves),
                ([3, 1, 1], id(&r, "stone")),
            ],
        );
        assert!(m.cutout.quad_count() < 10, "leaf faces were not merged");
        assert_eq!(m.solid.quad_count(), 6);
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
            assert!(mesh.translucent.decoded().all(|v| v.water == water));
        }
    }

    /// Underwater blades use the volume batch while retaining water geometry.
    #[test]
    fn submerged_plant_keeps_the_water_surface_and_volume() {
        let r = registry();
        let p = LocalPos::new(6, 7, 8).unwrap();
        let visual = [(p, id(&r, "flora"))].into_iter().collect();
        let chunk = chunk_with(&[([6, 7, 8], water_level(&r, 0))])
            .with_overlays(visual);
        let output = mesh_hood(&r, &ChunkNeighborhood::new(Arc::new(chunk)));
        assert_eq!(output.plants.len(), 1);
        assert_eq!(output.plants[0].cell, p);
        assert!(output.cutout.is_empty());
        assert!(!output.water.is_empty());
        assert!(!output.translucent.is_empty());
    }

    /// A submerged plant adds cutout faces while leaving the fluid surface and volume intact.
    #[test]
    fn underwater_cutout_and_fluid_share_one_cell() {
        let r = registry();
        let p = LocalPos::new(6, 7, 8).unwrap();
        let visual = [(p, id(&r, "leaves"))].into_iter().collect();
        let chunk = chunk_with(&[([6, 7, 8], water_level(&r, 0))])
            .with_overlays(visual);
        let output = mesh_hood(&r, &ChunkNeighborhood::new(Arc::new(chunk)));
        assert!(!output.cutout.is_empty());
        assert!(!output.water.is_empty());
        assert!(!output.translucent.is_empty());
    }

    /// State of the shipped water at `level`.
    fn water_level(r: &BlockRegistry, level: u8) -> BlockId {
        r.with_property(id(r, "liquid"), "level", &level.to_string())
            .unwrap()
    }

    /// Decoded quads of `b`, four vertices each.
    fn quads(b: &MeshBuffers) -> Vec<[crate::PackedVertex; 4]> {
        let vertices = verts(b);
        let (quads, tail) = vertices.as_chunks::<4>();
        assert!(tail.is_empty());
        quads.to_vec()
    }

    /// Culling, corner heights and the falling current must share one read per face.
    #[test]
    fn exposed_fluid_reads_each_face_neighbor_once() {
        use std::cell::Cell;
        let r = registry();
        let falling = water_level(&r, 8);
        let stream = water_level(&r, 1);
        let wall = id(&r, "stone");
        let reads = [const { Cell::new(0) }; 6];
        let diagonals = Cell::new(0);
        let sample = |offset: IVec3| {
            // Count only the middle plane, excluding flow-direction checks above or below.
            if offset.x != 0 && offset.z != 0 && offset.y == 0 {
                diagonals.set(diagonals.get() + 1);
            }
            if let Some(face) = Face::from_normal(offset) {
                let count = &reads[face.index()];
                count.set(count.get() + 1);
            }
            match offset {
                IVec3::ZERO => falling,
                IVec3::X => stream,
                IVec3::NEG_X => wall,
                _ => BlockId::AIR,
            }
        };
        let state = r.state(falling);
        let neighbors = Face::ALL.map(|side| sample(side.normal()));
        let surface =
            FluidSurface::new(&r, falling, IVec3::ZERO, neighbors, sample);
        let texture = r.block(state.block).flow_texture;
        let initial = diagonals.get();
        let mut flowing_top = false;
        state.for_each_face_group(IVec3::ZERO, |faces| {
            for face in faces {
                if let Some(quad) = surface.quad(face, texture) {
                    flowing_top |=
                        face.cull == Some(Face::Up) && quad.layer.is_some();
                    if let Some(currents) = quad.currents {
                        let prior = diagonals.get();
                        let mut alternative = face.clone();
                        alternative.texture.base_layer += 1;
                        let repeated = surface
                            .quad(&alternative, texture)
                            .unwrap()
                            .currents
                            .unwrap();
                        for (a, b) in currents.into_iter().zip(repeated) {
                            assert_eq!(a.velocity, b.velocity);
                            assert_eq!(a.impact, b.impact);
                            assert_eq!(a.still_layer + 1, b.still_layer);
                        }
                        assert_eq!(
                            diagonals.get(),
                            prior,
                            "reused corner stencil"
                        );
                    }
                }
            }
        });
        assert!(flowing_top);
        assert!((1..=8).contains(&(diagonals.get() - initial)));
        assert_eq!(reads.map(Cell::into_inner), [1; 6]);
    }

    /// A floor hides the bottom, but a ceiling above a lowered surface leaves a gap.
    #[test]
    fn water_contacts_only_full_height_horizontal_boundaries() {
        let r = registry();
        let stone = id(&r, "stone");
        let m = mesh(
            &r,
            &[
                ([4, 1, 4], stone),
                ([4, 2, 4], water_level(&r, 0)),
                ([4, 3, 4], stone),
            ],
        );
        let faces = quads(&m.translucent);
        assert_eq!(faces.len(), 5);
        assert!(faces.iter().all(|quad| quad[0].normal() != Vec3::NEG_Y));
        assert!(faces.iter().any(|quad| quad[0].normal() == Vec3::Y));
    }

    /// Corners average the four cells around them with vanilla weights, so neighboring
    /// surfaces meet without cracks and water hides every face it shares with water.
    #[test]
    fn fluid_corners_average_neighbors_like_vanilla() {
        let r = registry();
        let source = water_level(&r, 0);
        let m = mesh(
            &r,
            &[
                ([1, 0, 1], source),
                ([1, 1, 1], source),
                ([2, 1, 1], source),
            ],
        );
        let b = &m.translucent;
        // Lower cell: bottom and four full sides; upper cells: top, three sides, one bottom.
        assert_eq!(b.quad_count(), 14);
        // An open corner averages 8/9 (weight 10) with two empty cells (weight 1 each).
        let open = 1.0 + (8.0 / 9.0 * 10.0) / 12.0;
        // A corner on the seam also counts the other cell's 8/9 and one empty diagonal.
        let seam = 1.0 + (8.0 / 9.0 * 20.0) / 22.0;
        let tops: Vec<_> = quads(b)
            .into_iter()
            .filter(|q| q.iter().all(|v| v.position.y > 1.5))
            .collect();
        assert_eq!(tops.len(), 2);
        for top in &tops {
            assert!(top.iter().all(|v| v.face == crate::PackedVertex::TILTED));
            for v in top {
                let expected = if (v.position.x - 2.0).abs() < 1e-4 {
                    seam
                } else {
                    open
                };
                assert!((v.position.y - expected).abs() < 1e-4, "{v:?}");
            }
        }
        for (quad, center) in quads(b).iter().zip(&b.quad_centers) {
            let sum: Vec3 = quad.iter().map(|v| v.position).sum();
            assert!(center.abs_diff_eq(sum / 4.0, 1e-4));
            // Nothing is drawn on the seam between the two upper cells.
            assert!(!quad.iter().all(|v| {
                near([v.position.x], [2.0]) && v.position.y >= 1.0
            }));
            assert!(quad.iter().all(|v| v.water));
        }
        // The covered lower cell fills its whole height under water.
        assert!(quads(b).iter().any(|q| {
            q.iter().all(|v| near([v.position.z], [1.0]))
                && q.iter()
                    .any(|v| near([v.position.x, v.position.y], [1.0; 2]))
                && q.iter().any(|v| v.position.y == 0.0)
        }));
        assert_eq!(
            m.water.iter().map(|w| w.bounds.max.y).fold(0.0, f32::max),
            1.875,
            "the optical volume stops at the cell's own 8/9 height, in sixteenths"
        );
    }

    /// Moving tops and sides keep 32 texels per block along the current and down the fall.
    #[test]
    fn flowing_surfaces_sample_the_flow_texture_downstream() {
        let r = registry();
        let m = mesh(
            &r,
            &[
                ([1, 1, 1], water_level(&r, 0)),
                ([2, 1, 1], water_level(&r, 1)),
                ([6, 1, 6], water_level(&r, 0)),
            ],
        );
        let step = 1.0 / 256.0;
        for quad in quads(&m.translucent) {
            let [x, y, z] = [0, 1, 2].map(|axis| {
                quad.iter().map(|v| v.position[axis]).sum::<f32>() / 4.0
            });
            let still = x > 5.0;
            let code = quad[0].face;
            let top = code == face([0.0, 1.0, 0.0])
                || code == crate::PackedVertex::TILTED;
            let bottom = code == face([0.0, -1.0, 0.0]);
            // Vanilla draws every side with the flow texture, even beside still water.
            if bottom || (still && top) {
                assert!(quad.iter().all(|v| !v.flowing && v.layer == 3));
            } else {
                // Absolute offsets now follow the stream. Measure the texel span and
                // orientation from an endpoint instead of requiring a per-cell reset.
                if !top {
                    assert!(y > 1.0 && y < 2.0 && z > 0.0, "a side face");
                }
                for v in &quad {
                    assert!(v.flowing && v.layer == FLOW_LAYER);
                    let delta = v.position - quad[0].position;
                    let uv = v.uv - quad[0].uv;
                    let run = if top {
                        assert!((uv.x + delta.z * 0.5).abs() <= step);
                        delta.x
                    } else {
                        let width = delta.x.abs() + delta.z.abs();
                        assert!((uv.x.abs() - width * 0.5).abs() <= step);
                        0.
                    };
                    assert!(
                        (uv.y - (run - delta.y) * 0.5).abs() <= step,
                        "{v:?}"
                    );
                }
            }
        }
    }

    /// A straight stream has one continuous animated pattern across the lip, fall and landing.
    #[test]
    fn waterfall_uvs_meet_across_the_lip_column_and_runoff() {
        let r = registry();
        let cells = [
            ([1, 4, 2], 0),
            ([2, 4, 2], 1),
            ([3, 4, 2], 2),
            ([3, 3, 2], 8),
            ([3, 2, 2], 8),
            ([3, 1, 2], 8),
            ([4, 1, 2], 1),
        ]
        .map(|(p, level)| (p, water_level(&r, level)));
        let m = mesh(&r, &cells);
        let mut stream = Vec::new();
        for quad in quads(&m.translucent) {
            let normal = quad[0].normal();
            let top = normal == Vec3::Y || normal == Vec3::ZERO;
            let front = normal == Vec3::X && near([quad[0].position.x], [4.]);
            if top || front {
                assert!(
                    quad.iter().all(|v| v.flowing && v.layer == FLOW_LAYER)
                );
                stream.push(quad);
            }
            // There must be no horizontal cuts inside the column, even below the lip.
            assert!(!quad.iter().all(|v| v.position.x >= 3.
                && (2.0..=4.0).contains(&v.position.y)
                && near([v.position.y], [quad[0].position.y.round()])));
        }
        assert_eq!(stream.len(), 7);
        let mut joins = 0;
        for (i, quad) in stream.iter().enumerate() {
            for v in quad {
                for other in stream.iter().skip(i + 1).flatten() {
                    if v.position == other.position {
                        // The full 64-texel strip repeats only at integer UV offsets.
                        let delta = v.uv - other.uv;
                        assert!(
                            delta.abs_diff_eq(delta.round(), 1.0 / 256.0),
                            "phase jump at {:?}: {:?} vs {:?}",
                            v.position,
                            v.uv,
                            other.uv
                        );
                        joins += 1;
                    }
                }
            }
        }
        assert_eq!(joins, 12, "six shared edges, including the landing");
        assert_eq!(m.translucent.clamped(), 0);
    }

    /// Diagonal currents use a shared texture phase across independently meshed sections,
    /// including a negative boundary and coordinates beyond single-precision block accuracy.
    #[test]
    fn diagonal_waterfall_runoff_keeps_its_phase_across_chunks() {
        let r = registry();
        let column = |x, level| ([x, 2, 5], water_level(&r, level));
        let left = Arc::new(chunk_with(&[
            column(30, 1),
            column(31, 2),
            ([31, 2, 4], water_level(&r, 1)),
            ([31, 2, 6], water_level(&r, 3)),
        ]));
        let right = Arc::new(chunk_with(&[
            column(0, 3),
            column(1, 4),
            ([0, 2, 4], water_level(&r, 2)),
            ([0, 2, 6], water_level(&r, 4)),
        ]));
        let edge = |x, east: bool| {
            let (center, neighbor, side, seam) = if east {
                (&left, &right, IVec3::X, 32.)
            } else {
                (&right, &left, IVec3::NEG_X, 0.)
            };
            let mut hood = ChunkNeighborhood::new(Arc::clone(center));
            hood.insert(side, Arc::clone(neighbor));
            let b = ChunkMesher {
                registry: &r,
                neighborhood: &hood,
                scratch: &mut MeshScratch::new(),
            }
            .build_at(ChunkPos(IVec3::new(x, 0, -19)))
            .translucent;
            assert_eq!(b.clamped(), 0);
            let top = quads(&b)
                .into_iter()
                .find(|q| {
                    q[0].normal() == Vec3::ZERO
                        && q.iter().all(|v| (5.0..=6.0).contains(&v.position.z))
                        && q.iter().any(|v| near([v.position.x], [seam]))
                })
                .unwrap();
            assert!(top.iter().all(|v| v.flowing));
            [5., 6.].map(|z| {
                top.into_iter()
                    .find(|v| near([v.position.x, v.position.z], [seam, z]))
                    .unwrap()
            })
        };
        for x in [-1, 1_000_003] {
            let a = edge(x, true);
            let b = edge(x + 1, false);
            assert!(
                a[1].uv.y > a[0].uv.y,
                "the diagonal current travels south as well as east"
            );
            for (a, b) in a.into_iter().zip(b) {
                assert!(near([a.position.y], [b.position.y]));
                let delta = a.uv - b.uv;
                assert!(
                    delta.abs_diff_eq(delta.round(), 1.0 / 256.0),
                    "{delta}"
                );
            }
        }
    }

    /// The lips of a column and the pool underneath it must meet even across a chunk seam.
    #[test]
    fn waterfall_raises_pool_edge_and_steers_only_the_nearby_surface() {
        let r = registry();
        let pool = water_level(&r, 0);
        let column = water_level(&r, 8);
        let mut hood = ChunkNeighborhood::new(Arc::new(chunk_with(&[
            ([0, 1, 2], pool),
            ([1, 1, 2], pool),
            ([2, 1, 2], pool),
        ])));
        hood.insert(
            IVec3::NEG_X,
            Arc::new(chunk_with(&[([31, 1, 2], pool), ([31, 2, 2], column)])),
        );
        let b = mesh_hood(&r, &hood).translucent;
        let mut tops = 0;
        for q in quads(&b) {
            assert_ne!(q[0].normal(), Vec3::NEG_X, "no wall across the seam");
            if q[0].normal() != Vec3::Y && q[0].normal() != Vec3::ZERO {
                continue;
            }
            tops += 1;
            if q.iter().any(|v| v.position.x == 0.) {
                assert!(
                    q.iter()
                        .filter(|v| v.position.x == 0.)
                        .all(|v| near([v.position.y], [2.]))
                );
                assert!(
                    q.iter().all(|v| v.flowing),
                    "the landing has no outward motion"
                );
                // A full-strength square around the column makes the impact look tiled.
                for v in &q {
                    let strength = v.light & 3;
                    assert_eq!(
                        strength,
                        if v.position.x == 0. { 3 } else { 0 }
                    );
                }
                let edge = |x| {
                    q.iter().find(|v| near([v.position.x], [x])).unwrap().uv.y
                };
                assert!(
                    edge(1.) > edge(0.),
                    "the stream must leave the pillar"
                );
            } else {
                assert!(
                    q.iter().all(|v| !v.flowing),
                    "the farther pool stays calm"
                );
            }
        }
        assert_eq!(tops, 3);
    }

    /// A bend changes direction inside a quad but both sides of a negative
    /// chunk seam must publish identical velocities and optical weights.
    #[test]
    fn turning_stream_shares_velocity_at_both_ends_of_a_chunk_edge() {
        let r = registry();
        let left = Arc::new(chunk_with(&[
            ([30, 3, 4], water_level(&r, 0)),
            ([31, 3, 4], water_level(&r, 1)),
            ([31, 3, 5], water_level(&r, 2)),
            ([31, 3, 6], water_level(&r, 3)),
        ]));
        let right = Arc::new(chunk_with(&[
            ([0, 3, 4], water_level(&r, 2)),
            ([0, 3, 5], water_level(&r, 3)),
            ([0, 3, 6], water_level(&r, 3)),
            ([1, 3, 5], water_level(&r, 4)),
        ]));
        let edge =
            |x, center: &Arc<Chunk>, neighbor: &Arc<Chunk>, side: IVec3| {
                let mut hood = ChunkNeighborhood::new(Arc::clone(center));
                hood.insert(side, Arc::clone(neighbor));
                let output = ChunkMesher {
                    registry: &r,
                    neighborhood: &hood,
                    scratch: &mut MeshScratch::new(),
                }
                .build_at(ChunkPos(IVec3::new(x, 0, 0)));
                let top = quads(&output.translucent)
                    .into_iter()
                    .find(|quad| {
                        quad.iter().all(|v| {
                            v.position.y > 3.
                                && (5.0..=6.0).contains(&v.position.z)
                        }) && quad.iter().any(|v| {
                            near([v.position.x + (x * 32) as f32], [0.])
                        })
                    })
                    .unwrap();
                [5., 6.].map(|z| {
                    let v = top
                        .iter()
                        .find(|v| {
                            near(
                                [v.position.x + (x * 32) as f32, v.position.z],
                                [0., z],
                            )
                        })
                        .unwrap();
                    (v.current.unwrap(), v.light & 3)
                })
            };
        let west = edge(-1, &left, &right, IVec3::X);
        assert_eq!(west, edge(0, &right, &left, IVec3::NEG_X));
        assert_ne!(west[0].0.velocity, west[1].0.velocity);
        assert!(west.iter().all(|(c, _)| !c.impact));
    }

    /// Successive columns on the lake's diagonal cliff touch along one
    /// vertical edge. Their lighting must face the air, never the rock.
    #[test]
    fn diagonal_curtain_has_one_outward_direction_across_the_fold() {
        let r = registry();
        let mut cells = Vec::new();
        for y in 2..=5 {
            let level = water_level(&r, if y == 5 { 1 } else { 8 });
            cells.extend([([5, y, 5], level), ([6, y, 6], level)]);
            let back = if y == 5 {
                water_level(&r, 0)
            } else {
                id(&r, "stone")
            };
            cells.push(([6, y, 5], back));
        }
        let water = mesh(&r, &cells).translucent;
        let crease: Vec<_> = water
            .decoded()
            .filter(|v| near(v.position.to_array(), [6., 3., 6.]))
            .map(|v| v.current.unwrap())
            .collect();
        assert_eq!(crease.len(), 4);
        assert!(crease.iter().all(|v| v == &crease[0]));
        let flow = crease[0].velocity;
        assert!(flow.x < -0.6 && flow.z > 0.6 && flow.y < -0.95, "{flow}");
        // The low lip corner is shared by its top and both walls, with no
        // false pocket of still water where the outlet hangs over open air.
        let lip: Vec<_> = water
            .decoded()
            .filter(|v| {
                v.position.y > 5.
                    && near([v.position.x, v.position.z], [5., 6.])
            })
            .map(|v| v.current.unwrap())
            .collect();
        assert_eq!(lip.len(), 3);
        assert!(
            lip.iter()
                .all(|v| v == &lip[0] && v.velocity.y < -0.6 && !v.impact)
        );
    }

    /// The receiver owns the emitter even when the column and all visible
    /// foam lie in other chunks. Removing the column restores a quiet pool.
    #[test]
    fn pool_owns_one_landing_across_both_vertical_and_horizontal_seams() {
        let r = registry();
        let pool = water_level(&r, 0);
        let falling = water_level(&r, 8);
        let receiver = Arc::new(chunk_with(&[([31, 31, 5], pool)]));
        let surface =
            Arc::new(chunk_with(&[([0, 31, 5], pool), ([1, 31, 5], pool)]));
        let column = Arc::new(chunk_with(&[
            ([31, 0, 5], falling),
            ([31, 1, 5], falling),
        ]));
        let mut left = ChunkNeighborhood::new(Arc::clone(&receiver));
        left.insert(IVec3::X, Arc::clone(&surface));
        let mut right = ChunkNeighborhood::new(surface);
        right.insert(IVec3::NEG_X, Arc::clone(&receiver));
        let mut above = ChunkNeighborhood::new(Arc::clone(&column));
        above.insert(IVec3::NEG_Y, receiver);
        for running in [true, false] {
            let upper = if running {
                Arc::clone(&column)
            } else {
                Arc::new(Chunk::Uniform(BlockId::AIR))
            };
            left.insert(IVec3::Y, Arc::clone(&upper));
            right.insert(IVec3::Y - IVec3::X, upper);
            let wet = mesh_hood(&r, &left);
            let edge = mesh_hood(&r, &right);
            assert_eq!(wet.impacts.len(), usize::from(running));
            assert!(edge.impacts.is_empty());
            if running {
                assert!(mesh_hood(&r, &above).impacts.is_empty());
                assert_eq!(wet.impacts[0].cell, IVec3::new(31, 31, 5));
                assert!(wet.impacts[0].offset.x > 0.5);
            }
            let foam: Vec<_> = edge
                .translucent
                .decoded()
                .filter(|v| v.current.is_some_and(|c| c.impact))
                .collect();
            assert_eq!(!foam.is_empty(), running);
            assert!(
                foam.iter()
                    .all(|v| near([v.position.x, v.position.y], [0., 32.]))
            );
        }
    }

    /// The audio survey sees an open curtain before landing, but never counts
    /// the same cell twice or hears an isolated source or buried pipe.
    #[test]
    fn water_activity_tracks_exposed_currents_and_sparse_source_tops() {
        let r = registry();
        let source = water_level(&r, 0);
        let falling = water_level(&r, 8);
        let stone = id(&r, "stone");
        let running = mesh(
            &r,
            &[
                ([3, 6, 4], source),
                ([4, 6, 4], water_level(&r, 1)),
                ([4, 5, 4], falling),
                ([4, 4, 4], falling),
                ([3, 4, 4], stone),
                ([5, 4, 4], stone),
                ([4, 4, 3], stone),
                ([4, 4, 5], stone),
            ],
        );
        assert!(running.impacts.is_empty());
        assert_eq!(running.flows.len(), 2);
        assert!(
            running
                .flows
                .iter()
                .any(|f| f.level.is_falling() && f.cell.y == 5)
        );
        assert!(
            running
                .flows
                .iter()
                .any(|f| f.level.level() == 1 && f.slope > 0.)
        );
        assert!(mesh(&r, &[([4, 4, 4], source)]).flows.is_empty());
        let sheet: Vec<_> = (4..12)
            .flat_map(|z| (4..12).map(move |x| ([x, 4, z], source)))
            .collect();
        let flat = mesh(&r, &sheet);
        assert_eq!(flat.flows.len(), 16);
        assert!(flat.flows.iter().all(|f| f.level.is_source()));
        assert!(flat.impacts.is_empty());
    }

    /// Only a supported falling stream splashes on dry ground. A dangling
    /// column, ordinary vertical source stack and flat lake must stay quiet.
    #[test]
    fn ground_spray_requires_an_actual_landing() {
        let r = registry();
        let stone = id(&r, "stone");
        let pool = water_level(&r, 0);
        for (top, bottom, support, count) in
            [(1, 8, stone, 1), (8, 8, BlockId::AIR, 0), (0, 0, stone, 0)]
        {
            let m = mesh(
                &r,
                &[
                    ([4, 6, 4], water_level(&r, top)),
                    ([4, 5, 4], water_level(&r, bottom)),
                    ([4, 4, 4], support),
                ],
            );
            assert_eq!(m.impacts.len(), count);
            // An isolated first contact already churns at the floor, even
            // before the next scheduled tick can spread water onto the bed.
            let wet_edge = m.translucent.decoded().any(|v| {
                near([v.position.y], [5.])
                    && v.current.is_some_and(|c| c.impact)
            });
            assert_eq!(wet_edge, count == 1);
        }
        // A lip may cover a one-cell notch beside the real descending
        // column. Its concealed solid contact must not spray above the lake.
        let notch = mesh(
            &r,
            &[
                ([4, 6, 4], water_level(&r, 1)),
                ([4, 5, 4], water_level(&r, 8)),
                ([4, 4, 4], stone),
                ([3, 5, 4], stone),
                ([4, 5, 3], stone),
                ([4, 5, 5], stone),
                ([5, 5, 4], water_level(&r, 8)),
                ([5, 6, 4], water_level(&r, 1)),
            ],
        );
        assert!(notch.impacts.is_empty());
        let m = mesh(&r, &[([3, 1, 4], pool), ([4, 1, 4], pool)]);
        assert!(m.impacts.is_empty());
        assert!(
            m.translucent
                .decoded()
                .all(|v| !v.current.is_some_and(|c| c.impact))
        );
    }

    /// A low opaque slab hides a shallow side but must leave a taller or raised side visible.
    #[test]
    fn waterfall_side_culling_respects_the_height_of_both_ends() {
        let r = registry();
        for (level, wall, visible) in [
            (7, "slab", false),
            (0, "slab", true),
            (7, "upper_slab", true),
            (0, "stone", false),
            (0, "glass", true),
        ] {
            let m = mesh(
                &r,
                &[
                    ([2, 2, 2], water_level(&r, level)),
                    ([3, 2, 2], id(&r, wall)),
                ],
            );
            let east = m
                .translucent
                .decoded()
                .any(|v| v.water && v.normal() == Vec3::X);
            assert_eq!(east, visible, "level {level}, wall {wall}");
        }
        // A column feeding the south end lifts just that corner above the slab.
        let m = mesh(
            &r,
            &[
                ([2, 2, 2], water_level(&r, 7)),
                ([3, 2, 2], id(&r, "slab")),
                ([2, 2, 3], water_level(&r, 8)),
                ([2, 3, 3], water_level(&r, 1)),
            ],
        );
        assert!(
            quads(&m.translucent).iter().any(|q| {
                q[0].normal() == Vec3::X
                    && q.iter().all(|v| v.position.z <= 3.)
                    && q.iter().any(|v| near([v.position.y], [3.]))
                    && q.iter().any(|v| (2.01..2.5).contains(&v.position.y))
            }),
            "the high end must stay visible"
        );
    }

    /// A single raised diagonal still needs a geometric normal on the non-flat triangle.
    #[test]
    fn waterfall_tilts_the_pool_even_when_three_corners_are_level() {
        let r = registry();
        let pool = water_level(&r, 0);
        for (x, z) in [(1, 1), (3, 1), (1, 3), (3, 3)] {
            let mut cells: Vec<_> = (1..=3)
                .flat_map(|x| (1..=3).map(move |z| ([x, 1, z], pool)))
                .collect();
            cells.push(([x, 2, z], water_level(&r, 8)));
            let b = mesh(&r, &cells).translucent;
            let q = quads(&b)
                .into_iter()
                .find(|q| {
                    q.iter().all(|v| {
                        v.position.y > 1.
                            && (2.0..=3.0).contains(&v.position.x)
                            && (2.0..=3.0).contains(&v.position.z)
                    })
                })
                .unwrap();
            assert!(
                q.iter().all(|v| v.face == crate::PackedVertex::TILTED),
                "diagonal ({x}, {z}) lost its slope"
            );
        }
    }

    /// Air lowers the outer surface and its side walls; adjacent water keeps a closed volume.
    #[test]
    fn exposed_liquid_changes_geometry_and_sort_centers() {
        let r = registry();
        let water = id(&r, "lowered");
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
        let vertices = verts(b);
        let (quads, tail) = vertices.as_chunks::<4>();
        assert!(tail.is_empty());
        for (quad, center) in quads.iter().zip(&b.quad_centers) {
            assert!(quad.iter().all(|v| v.position.y <= 1.875));
            let sum: Vec3 = quad.iter().map(|v| v.position).sum();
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
            boxes.into_iter().map(|v| v.bounds).collect::<Vec<_>>(),
            [2.0, 5.0].map(|x| Aabb {
                min: Vec3::new(x, 3.0, 1.0),
                max: Vec3::new(x + 2.0, 4.875, 3.0),
            })
        );
    }

    /// Skipping fully enclosed fluid geometry must preserve all submerged optical cells.
    #[test]
    fn water_keeps_the_volume_of_a_hidden_interior() {
        let r = registry();
        let pool = water_level(&r, 0);
        let mut cells = Vec::new();
        for x in 1..=3 {
            for y in 1..=3 {
                for z in 1..=3 {
                    cells.push(([x, y, z], pool));
                }
            }
        }
        let m = mesh(&r, &cells);
        assert_eq!(m.translucent.quad_count(), 6 * 9);
        assert_eq!(m.water.len(), 1);
        assert_eq!(m.water[0].bounds.min, Vec3::ONE);
        assert_eq!(m.water[0].bounds.max, Vec3::new(4., 3.875, 4.));
    }

    /// A taller cell owns only the exposed band, even when the adjacent cap is in a diagonal chunk.
    #[test]
    fn liquid_height_step_reads_horizontal_and_vertical_chunk_neighbors() {
        let r = registry();
        let water = id(&r, "lowered");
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
        let vertices = verts(&b);
        let band = &vertices[seam * 4..seam * 4 + 4];
        assert_eq!(band[0].face, face([1.0, 0.0, 0.0]));
        assert_eq!(
            band.iter()
                .filter(|v| (v.position.y - 31.875).abs() < 1e-6)
                .count(),
            2
        );
        assert_eq!(
            band.iter()
                .filter(|v| (v.position.y - 32.0).abs() < 1e-6)
                .count(),
            2
        );
        // Only the top two texel rows belong on the exposed side band.
        for v in band {
            assert!((v.uv.y - (32.0 - v.position.y)).abs() < 1e-6);
        }
        assert!(b.quad_centers.contains(&Vec3::new(31.0, 31.5, 5.5)));
        assert!(vertices.iter().all(|v| v.face != face([0.0, 1.0, 0.0])));

        let mut cap_hood = ChunkNeighborhood::new(cap);
        cap_hood.insert(
            IVec3::NEG_Y,
            Arc::new(chunk_with(&[([31, 31, 5], water)])),
        );
        assert!(
            mesh_hood(&r, &cap_hood)
                .solid
                .decoded()
                .any(|v| v.face == face([0.0, -1.0, 0.0]))
        );

        hood.insert(
            IVec3::X + IVec3::Y,
            Arc::new(chunk_with(&[([0, 0, 5], water)])),
        );
        let capped = mesh_hood(&r, &hood).translucent;
        assert!(capped.decoded().all(|v| v.face != face([1.0, 0.0, 0.0])));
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
        let corner = b
            .decoded()
            .find(|v| {
                near(v.position.to_array(), [1.0, 1.0, 1.0])
                    && v.face == face([0.0, 1.0, 0.0])
            })
            .unwrap();
        // Unlit, with the darkest AO level.
        assert_eq!(corner.light, 0);
    }

    #[test]
    fn ao_flips_quad_toward_bright_diagonal() {
        let r = registry();
        let s = id(&r, "stone");
        // One occluder darkens a single corner of the top face.
        let m = mesh(&r, &[([1, 0, 1], s), ([0, 1, 0], s)]);
        let b = &m.solid;
        let vertices = verts(b);
        let top = (0..b.quad_count())
            .find(|q| vertices[q * 4].face == face([0.0, 1.0, 0.0]))
            .unwrap();
        let tri = &b.indices[top * 6..top * 6 + 6];
        // Open corners carry AO level 3.
        let dark = (0..4u32)
            .find(|v| vertices[top * 4 + *v as usize].light & 3 < 3)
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
        let top_side: Vec<u16> = b
            .decoded()
            .filter(|v| {
                (v.position.y - 5.5).abs() < 1e-6
                    && v.face == face([0.0, 0.0, -1.0])
            })
            .map(|v| v.light)
            .collect();
        assert_eq!(top_side.len(), 2);
        // Unlit with open AO.
        assert!(top_side.iter().all(|&light| light == 3), "{top_side:?}");
    }

    #[test]
    fn open_face_has_full_brightness() {
        let r = registry();
        let m = mesh(&r, &[([5, 5, 5], id(&r, "stone"))]);
        assert!(m.solid.decoded().all(|v| v.light == 3));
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
                mesh.water.into_iter().map(|v| v.bounds).collect::<Vec<_>>(),
                [Aabb {
                    min: Vec3::new(-32.0, 32.0, 64.0),
                    max: Vec3::new(0.0, 64.0, 96.0),
                }],
                "{name}"
            );
            assert_eq!(scratch.padded.get(0, 0, 0), BlockId::AIR, "{name}");
        }
    }

    /// Invisible water still carries the lamp gradient from a diagonally neighboring chunk.
    #[test]
    fn buried_water_uses_cell_lighting_across_a_chunk_corner() {
        use voxel_chunk::{SkyHeights, SkyScan};
        let registry = registry();
        let mut hood = buried_uniform(id(&registry, "liquid"));
        let air = Chunk::Uniform(BlockId::AIR);
        let roof = Chunk::Uniform(id(&registry, "stone"));
        let mut layers = [&air; SkyScan::LAYERS];
        layers[(2 - ChunkPos::MIN_Y) as usize] = &roof;
        let heights = Arc::new(SkyHeights::from(&SkyScan {
            layers,
            registry: &registry,
        }));
        let sky = SkyNeighborhood::from_columns(|_| Some(Arc::clone(&heights)));
        let mut scratch = MeshScratch::new();
        for lamp in [0, 15, 0] {
            let corner = if lamp == 0 {
                BlockId::AIR
            } else {
                id(&registry, "lamp")
            };
            hood.insert(
                IVec3::new(1, 0, 1),
                Arc::new(chunk_with(&[([0, 16, 0], corner)])),
            );
            let mesh = ChunkMesher {
                registry: &registry,
                neighborhood: &hood,
                scratch: &mut scratch,
            }
            .build_with_sky(ChunkPos::default(), &sky);
            assert!(mesh.is_empty());
            for (point, level) in [
                (Vec3::new(31.5, 16.5, 31.5), if lamp == 0 { 0 } else { 13 }),
                (Vec3::splat(0.5), 0),
            ] {
                let volume = mesh
                    .water
                    .iter()
                    .find(|v| {
                        point.cmpge(v.bounds.min).all()
                            && point.cmplt(v.bounds.max).all()
                    })
                    .unwrap();
                assert_eq!(volume.light, LightLevels::new(0, level));
            }
            if lamp == 0 {
                assert_eq!(mesh.water.len(), 1);
            }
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
        let water = id(&r, "lowered");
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
            assert!(
                b.decoded()
                    .all(|v| v.face == face(side.normal().as_vec3().to_array()))
            );
            assert_eq!(b.quad_count(), 1);
        }
    }

    #[test]
    fn vertices_hold_layer_and_ao() {
        let r = registry();
        let s = id(&r, "stone");
        let m = mesh(&r, &[([1, 0, 1], s), ([0, 1, 1], s), ([1, 1, 0], s)]);
        let b = &m.solid;
        // stone uses array layer 0; the occluded corner of its top face is
        // the darkest.
        assert!(b.decoded().all(|v| v.layer == 0));
        let corner = b
            .decoded()
            .find(|v| {
                near(v.position.to_array(), [1.0, 1.0, 1.0])
                    && v.face == face([0.0, 1.0, 0.0])
            })
            .unwrap();
        // Unlit, with the darkest AO level.
        assert_eq!(corner.light, 0);
    }

    #[test]
    fn glass_vertices_name_their_base_layer() {
        let r = registry();
        let m = mesh(&r, &[([1, 1, 1], id(&r, "glass"))]);
        // glass sits at base layer 3 with 4 frames; frames no longer ride
        // on vertices.
        assert!(
            m.translucent
                .decoded()
                .all(|v| (v.layer, v.light) == (3, 3))
        );
    }

    /// Area of quad `q`: the lengths of its two edges from corner 0.
    fn quad_area(b: &MeshBuffers, q: usize) -> f32 {
        let p = |i: usize| {
            crate::PackedVertex::from(b.vertices()[q * 4 + i]).position
        };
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
        let vertices = verts(&m.solid);
        let top = (0..6)
            .find(|q| vertices[q * 4].face == face([0., 1., 0.]))
            .unwrap();
        let max = vertices[top * 4..top * 4 + 4]
            .iter()
            .fold(0.0f32, |a, v| a.max(v.uv.max_element()));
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
        let vertices = verts(&b);
        let shaded: Vec<usize> = (0..b.quad_count())
            .filter(|q| {
                let ao = &vertices[q * 4..q * 4 + 4];
                ao.iter().any(|v| v.light != ao[0].light)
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
