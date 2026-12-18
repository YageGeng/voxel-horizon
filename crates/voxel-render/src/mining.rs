//! One model-conforming damage overlay, independent of chunk mesh rebuilds.

use bevy::asset::RenderAssetUsages;
use bevy::mesh::{
    Indices, MeshTag, MeshVertexAttribute, PrimitiveTopology,
    VertexAttributeValues, VertexFormat,
};
use bevy::pbr::MaterialPlugin;
use bevy::prelude::*;
use bevy::render::render_resource::AsBindGroup;
use bevy::render::storage::ShaderBuffer;
use bevy::shader::ShaderRef;
use typed_builder::TypedBuilder;
use voxel_assets::{BlockTextures, Blocks};
use voxel_block::{BlockId, BlockRegistry, Face, Layer, ResourceLocation};
use voxel_core::GameState;

use voxel_mesh::{CellSurface, FaceSpan, SurfaceQuad};

/// Discrete visual state. Idle mining allocates no mesh or entity.
#[derive(Default, Resource, PartialEq, Eq)]
pub struct MiningCracks(pub Option<CrackTarget>);

/// The world cell and baked model on which to draw one of the ten crack stages.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CrackTarget {
    model: Overlay,
    /// Zero-based index of the `destroy_stage_N` texture.
    stage: u8,
}

/// Geometry identity includes neighbor-dependent surfaces but excludes the damage stage.
#[derive(Clone, Copy, Component, Debug, Eq, PartialEq)]
struct Overlay {
    cell: IVec3,
    state: BlockId,
    spans: Option<FaceSpans>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct FaceSpans {
    open: FaceSpan,
    sides: [FaceSpan; 6],
}

impl CrackTarget {
    /// Quantizes normalized progress into the ten destroy stage textures.
    #[must_use]
    pub fn new(cell: IVec3, state: BlockId, progress: f64) -> Self {
        #[expect(
            clippy::cast_sign_loss,
            reason = "progress is clamped to a nonnegative range"
        )]
        let stage = (progress.clamp(0.0, 1.0) * 10.0) as u8;
        Self {
            model: Overlay {
                cell,
                state,
                spans: None,
            },
            stage: stage.min(9),
        }
    }

    /// Resolves the shape against a live neighborhood; the callback reads offsets from the target.
    pub fn with_neighbors(
        mut self,
        registry: &BlockRegistry,
        sample: impl Fn(IVec3) -> BlockId,
    ) -> Self {
        self.model.spans = Some(FaceSpans::from(&CellSurface::new(
            registry,
            registry.state(self.model.state),
            sample,
        )));
        self
    }
}

impl<F: Fn(IVec3) -> BlockId> From<&CellSurface<'_, F>> for FaceSpans {
    /// Stores only geometry decisions so unrelated changes in neighbor identity reuse the mesh.
    fn from(surface: &CellSurface<'_, F>) -> Self {
        Self {
            open: surface.span(None),
            sides: Face::ALL.map(|side| surface.span(Some(side))),
        }
    }
}

impl Overlay {
    /// Lift only the decal geometry. Its shader must hash the original surface at half-cell ties.
    const NORMAL_OFFSET: f32 = 0.001;

    /// Uses the terrain's world-positioned model choices, height clipping and face culling.
    fn mesh(self, registry: &BlockRegistry) -> Mesh {
        let state = registry.state(self.state);
        let height = registry.block(state.block).exposed_height;
        let spans = self.spans.unwrap_or_else(|| {
            FaceSpans::from(&CellSurface::new(registry, state, |_| {
                BlockId::AIR
            }))
        });
        let mut positions = Vec::new();
        let mut normals = Vec::new();
        let mut uvs = Vec::new();
        let mut decals = Vec::new();
        let mut surfaces = Vec::new();
        let mut indices = Vec::new();
        let cutoff = match state.layer {
            Layer::Opaque => 0,
            Layer::Cutout => 128,
            Layer::Translucent => 1,
        };
        state.for_each_face_group(self.cell, |faces| {
            for face in faces {
                let span = face
                    .cull
                    .and_then(|side| spans.sides.get(side.index()))
                    .unwrap_or(&spans.open);
                let Some(bounds) = span.bounds(height) else {
                    continue;
                };
                let quad = SurfaceQuad::clipped(face, bounds);
                let i = positions.len() as u32;
                indices.extend([i, i + 1, i + 2, i, i + 2, i + 3]);
                // A subpixel normal offset keeps both full faces and narrow fence rails depth-tested.
                positions.extend(quad.corners.map(|p| {
                    (p + face.normal * Self::NORMAL_OFFSET).to_array()
                }));
                normals.extend([face.normal.to_array(); 4]);
                uvs.extend(quad.uvs.map(|uv| uv.to_array()));
                decals.extend(quad.decal_uvs(face.normal));
                // These bytes remain constant across the quad; UV1 is dedicated to local decal coordinates.
                let [lo, hi] = face.texture.base_layer.to_le_bytes();
                // Preserve the paint role so cracks select the same animated top as the terrain.
                // The blended pipeline always samples its authored layer, even on a turf paint.
                let role = match state.layer {
                    Layer::Translucent => 0,
                    _ => registry
                        .paint(face.paint)
                        .biome
                        .map_or(0, |role| role as u8),
                };
                surfaces.extend([[lo, hi, cutoff, role]; 4]);
            }
        });
        Mesh::new(
            PrimitiveTopology::TriangleList,
            RenderAssetUsages::RENDER_WORLD,
        )
        .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, positions)
        .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, normals)
        .with_inserted_attribute(Mesh::ATTRIBUTE_UV_0, uvs)
        .with_inserted_attribute(Mesh::ATTRIBUTE_UV_1, decals)
        .with_inserted_attribute(
            MeshVertexAttribute {
                format: VertexFormat::Unorm8x4,
                ..Mesh::ATTRIBUTE_COLOR
            },
            VertexAttributeValues::Unorm8x4(surfaces),
        )
        .with_inserted_indices(Indices::U32(indices))
    }
}

/// One immutable material across all targets and stages.
#[derive(Asset, AsBindGroup, TypePath, Debug, Clone, TypedBuilder)]
struct CrackMaterial {
    #[texture(0, dimension = "2d_array")]
    #[sampler(1)]
    array: Handle<Image>,
    #[storage(2, read_only)]
    animations: Handle<ShaderBuffer>,
    // Base alpha and the current stage can be in different physical arrays.
    #[texture(3, dimension = "2d_array")]
    extra_array: Handle<Image>,
    // Use the mesh's actual lift when recovering the unshifted world position.
    #[uniform(4)]
    normal_offset: f32,
    // Share the turf module's binding with the world material.
    #[uniform(131)]
    turf_layers: UVec4,
}

impl Material for CrackMaterial {
    /// Reads the stage's array layer from the mesh instance tag.
    fn fragment_shader() -> ShaderRef {
        "shaders/mining_cracks.wesl".into()
    }
    /// Only marked texels darken the underlying block.
    fn alpha_mode(&self) -> AlphaMode {
        AlphaMode::Blend
    }
    /// A cosmetic decal must never modify the depth prepass.
    fn enable_prepass() -> bool {
        false
    }
    /// Crack geometry is never a shadow caster.
    fn enable_shadows() -> bool {
        false
    }
}

/// The shared material and the array layer of each `destroy_stage_N` block texture.
#[derive(Resource)]
struct OverlayMaterial {
    material: Handle<CrackMaterial>,
    stages: [u16; 10],
}

impl Overlay {
    /// Binds the current pack and finds its destroy stages; a pack without them draws no cracks.
    fn prepare(
        mut commands: Commands<'_, '_>,
        textures: Res<'_, BlockTextures>,
        mut materials: ResMut<'_, Assets<CrackMaterial>>,
    ) {
        let mut stages = [0; 10];
        for (index, layer) in stages.iter_mut().enumerate() {
            let found = ResourceLocation::new(
                ResourceLocation::DEFAULT_NAMESPACE,
                &format!("block/destroy_stage_{index}"),
            )
            .ok()
            .and_then(|id| textures.table.get(&id));
            let Some(texture) = found else {
                tracing::error!(
                    "mining cracks disabled: the content pack has no block/destroy_stage_{} texture",
                    index
                );
                return;
            };
            *layer = texture.base_layer;
        }
        commands.insert_resource(OverlayMaterial {
            material: materials.add(
                CrackMaterial::builder()
                    .array(textures.array.clone())
                    .extra_array(textures.extra().clone())
                    .animations(textures.animations.clone())
                    .normal_offset(Self::NORMAL_OFFSET)
                    .turf_layers(textures.turf_layers())
                    .build(),
            ),
            stages,
        });
    }

    /// Reuses the entity and geometry across stage changes, dropping the mesh handle on cancel.
    fn sync(
        mut commands: Commands<'_, '_>,
        cracks: Res<'_, MiningCracks>,
        blocks: Res<'_, Blocks>,
        material: Res<'_, OverlayMaterial>,
        mut meshes: ResMut<'_, Assets<Mesh>>,
        mut drawn: Query<'_, '_, (Entity, &Self, &mut MeshTag)>,
    ) {
        // The tag names the stage texture's layer directly.
        let layer = |target: CrackTarget| {
            let stage = material.stages.get(usize::from(target.stage));
            MeshTag::new(u32::from(stage.copied().unwrap_or_default()))
        };
        if let Ok((entity, overlay, mut tag)) = drawn.single_mut() {
            if let Some(target) = cracks.0
                && target.model == *overlay
            {
                tag.set_if_neq(layer(target));
                return;
            }
            commands.entity(entity).despawn();
        }
        if let Some(target) = cracks.0 {
            commands.spawn((
                target.model,
                Mesh3d(meshes.add(target.model.mesh(&blocks.0))),
                MeshMaterial3d(material.material.clone()),
                layer(target),
                Transform::from_translation(target.model.cell.as_vec3()),
                DespawnOnExit(GameState::InGame),
            ));
        }
    }
}

pub(crate) struct MiningOverlayPlugin;

impl Plugin for MiningOverlayPlugin {
    /// Schedules visual updates before transform propagation and only on damage transitions.
    fn build(&self, app: &mut App) {
        app.init_resource::<MiningCracks>()
            .add_plugins(MaterialPlugin::<CrackMaterial>::default())
            .add_systems(OnEnter(GameState::InGame), Overlay::prepare)
            .add_systems(
                PostUpdate,
                Overlay::sync
                    .before(bevy::transform::TransformSystems::Propagate)
                    .run_if(resource_exists::<Blocks>)
                    .run_if(resource_exists::<OverlayMaterial>)
                    .run_if(resource_changed::<MiningCracks>),
            );
    }
}
