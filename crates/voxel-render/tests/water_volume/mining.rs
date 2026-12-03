//! Offscreen comparisons of production terrain against the same terrain under mining damage.

use super::{Scene, View};
use bevy::{asset::RenderAssetUsages, prelude::*};
use std::sync::Arc;
use voxel_assets::Blocks;
use voxel_block::{
    BlockDataFile, BlockId, BlockRegistry, BlockStateFile, FromJson, Layer,
    ModelFile, RegistryBuilder, ResourceLocation, TextureRef, TextureTable,
};
use voxel_chunk::{Chunk, ChunkNeighborhood, ChunkPos};
use voxel_mesh::{ChunkMesher, MeshScratch};
use voxel_render::{CrackTarget, MeshBuffersExt, MiningCracks, VoxelMaterials};

const POST: &str = r#"{"elements":[{"from":[4,0,0],"to":[12,16,16],"shade":false,
    "faces":{"south":{"texture":"block/t","uv":[0,0,0.5,0.5]}}}]}"#;
const CUBE: &str = r#"{"elements":[{"from":[0,0,0],"to":[16,16,16],"shade":false,"faces":{
    "down":{"texture":"block/t","cullface":"down"}, "up":{"texture":"block/t","cullface":"up"},
    "north":{"texture":"block/t","cullface":"north"}, "south":{"texture":"block/t","cullface":"south"},
    "east":{"texture":"block/t","cullface":"east"}, "west":{"texture":"block/t","cullface":"west"}
}}]}"#;

struct MiningScene {
    renderer: Scene,
    state: BlockId,
    terrain: Option<Entity>,
}

impl MiningScene {
    /// Starts a real voxel renderer with one authored block kind directly in front of the camera.
    fn new(data: &str, model: &str) -> Self {
        let id =
            |name: &str| name.parse::<ResourceLocation>().expect("valid id");
        let variants = BlockStateFile::from_json(
            r#"{"variants":{"":{"model":"block/model"}}}"#,
        )
        .expect("state");
        let registry = RegistryBuilder::builder()
            .states(&[(id("subject"), variants)].into())
            .data(
                &[(
                    id("subject"),
                    BlockDataFile::from_json(data).expect("data"),
                )]
                .into(),
            )
            .models(
                &[(
                    id("block/model"),
                    ModelFile::from_json(model).expect("model"),
                )]
                .into(),
            )
            .textures(&TextureTable(
                [(id("block/t"), TextureRef::default())].into(),
            ))
            .tags(&default())
            .build()
            .build()
            .expect("valid fixture registry");
        let state = registry.default_state(
            registry.block_by_name("subject").expect("subject exists"),
        );
        let mut renderer = Scene::new(&[View::Dry], UVec2::splat(View::SIZE));
        let camera = renderer.views.first().expect("one dry camera").1;
        let world = renderer.app.world_mut();
        world.insert_resource(Blocks(Arc::new(registry)));
        world
            .get_mut::<Transform>(camera)
            .expect("camera")
            .translation = Vec3::new(0.5, 0.5, 2.5);
        Self {
            renderer,
            state,
            terrain: None,
        }
    }

    /// Rebuilds terrain from the same neighborhood that supplies the overlay's visibility decisions.
    fn arrange(&mut self, neighbors: &[IVec3]) -> ChunkNeighborhood {
        let mut chunk = Chunk::Uniform(BlockId::AIR);
        for &cell in std::iter::once(&IVec3::ZERO).chain(neighbors) {
            chunk.set(ChunkPos::from_world(cell).1, self.state);
        }
        let neighborhood = ChunkNeighborhood::new(Arc::new(chunk));
        let world = self.renderer.app.world_mut();
        if let Some(entity) = self.terrain.take() {
            world.despawn(entity);
        }
        let registry = &world.resource::<Blocks>().0;
        let layer = registry.state(self.state).layer;
        let data = ChunkMesher {
            registry,
            neighborhood: &neighborhood,
            scratch: &mut MeshScratch::new(),
        }
        .build();
        let mesh = match layer {
            Layer::Cutout => data.cutout,
            Layer::Translucent => data.translucent,
            Layer::Opaque => data.solid,
        }
        .into_mesh(RenderAssetUsages::RENDER_WORLD);
        let mesh = world.resource_mut::<Assets<Mesh>>().add(mesh);
        let material =
            world.resource::<VoxelMaterials>().for_layer(layer).clone();
        self.terrain =
            Some(world.spawn((Mesh3d(mesh), MeshMaterial3d(material))).id());
        neighborhood
    }

    /// Captures linear red to identify pixels darkened by the overlay independently of terrain color.
    fn capture(
        &mut self,
        neighborhood: &ChunkNeighborhood,
        progress: Option<f64>,
    ) -> Vec<f32> {
        let world = self.renderer.app.world_mut();
        let registry: &BlockRegistry = &world.resource::<Blocks>().0;
        let target = progress.map(|fraction| {
            CrackTarget::new(IVec3::ZERO, self.state, fraction)
                .with_neighbors(registry, |offset| {
                    neighborhood.block_at(offset)
                })
        });
        world.resource_mut::<MiningCracks>().0 = target;
        let mut pixels = Vec::new();
        self.renderer.readback("mining", |_, image| {
            for y in 0..View::SIZE {
                for x in 0..View::SIZE {
                    pixels.push(
                        image
                            .get_color_at(x, y)
                            .expect("target pixel")
                            .to_linear()
                            .red,
                    );
                }
            }
        });
        pixels
    }
}

/// Returns screen coordinates whose red intensity fell when damage was shown.
fn damaged(before: &[f32], after: &[f32]) -> Vec<UVec2> {
    assert_eq!(before.len(), (View::SIZE * View::SIZE) as usize);
    assert_eq!(before.len(), after.len());
    before
        .iter()
        .zip(after)
        .enumerate()
        .filter_map(|(i, (a, b))| {
            (a - b > 0.08).then_some(UVec2::new(
                i as u32 % View::SIZE,
                i as u32 / View::SIZE,
            ))
        })
        .collect()
}

/// Even a post that samples a single base texel must display a growing, depth-tested damage pattern.
#[test]
#[ignore = "requires a GPU adapter for offscreen readback"]
fn cracks_grow_on_the_model_and_disappear_on_cancel() {
    let mut scene =
        MiningScene::new(r#"{"solid":true,"render_layer":"cutout"}"#, POST);
    let cells = scene.arrange(&[]);
    let base = scene.capture(&cells, None);
    let early = damaged(&base, &scene.capture(&cells, Some(0.0)));
    let late = damaged(&base, &scene.capture(&cells, Some(0.95)));
    assert!(!early.is_empty() && late.len() > early.len());
    assert!(late.iter().all(|p| p.x.abs_diff(View::CENTER) <= 14));
    assert!(damaged(&base, &scene.capture(&cells, None)).is_empty());
}

/// At the same damage stage a lowered top stays clear above its waterline and a shared face disappears.
#[test]
#[ignore = "requires a GPU adapter for offscreen readback"]
fn cracks_follow_lowered_and_neighbor_culled_faces() {
    let mut scene = MiningScene::new(
        r#"{"solid":true,"render_layer":"translucent","cull_same":true,"surface_drop":8}"#,
        CUBE,
    );
    let cells = scene.arrange(&[]);
    let base = scene.capture(&cells, None);
    let pixels = damaged(&base, &scene.capture(&cells, Some(0.95)));
    assert!(
        !pixels.is_empty(),
        "missing damage on the lowered front face"
    );
    assert!(
        pixels.iter().all(|p| p.y >= View::CENTER),
        "damage above the lowered surface"
    );
    // Leave progress unchanged while a translucent neighbor hides the front face.
    let cells = scene.arrange(&[IVec3::Z]);
    let covered = scene.capture(&cells, Some(0.95));
    let base = scene.capture(&cells, None);
    assert!(
        damaged(&base, &covered).is_empty(),
        "shared internal face showed damage through its neighbor"
    );
}
