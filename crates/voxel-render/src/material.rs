//! The voxel material: StandardMaterial lighting with an array texture.

use bevy::mesh::MeshVertexBufferLayoutRef;
use bevy::pbr::{
    ExtendedMaterial, MaterialExtension, MaterialExtensionKey,
    MaterialExtensionPipeline, MeshPipelineKey,
};
use bevy::prelude::*;
use bevy::render::render_resource::{
    AsBindGroup, Face, RenderPipelineDescriptor, SpecializedMeshPipelineError,
};
use bevy::render::storage::ShaderBuffer;
use bevy::shader::ShaderRef;
use voxel_assets::BlockTextures;
use voxel_block::Layer;

use crate::water::scene::WaterScene;

/// Material extension binding the block texture array and its
/// animation table.
#[derive(Asset, AsBindGroup, Clone, Debug, Reflect)]
pub struct VoxelExt {
    /// All block textures, one layer per texture or animation frame.
    #[texture(100, dimension = "2d_array")]
    #[sampler(101)]
    pub array: Handle<Image>,
    /// `[frames, frame_ms]` per array layer, for texture animation.
    ///
    /// Read in the fragment stage, so the adapter must support fragment
    /// storage buffers (not WebGL2 or downlevel GL).
    #[storage(102, read_only)]
    pub animations: Handle<ShaderBuffer>,
    /// Water intervals shared across every blended voxel surface.
    #[storage(103, read_only)]
    pub water: Handle<ShaderBuffer>,
}

impl VoxelExt {
    /// Prepass and shadow shader: alpha-tests cutout texels.
    const PREPASS_SHADER: &str = "shaders/voxel_prepass.wesl";

    /// Forward fragment shader: picks the array layer and animation frame.
    const SHADER: &str = "shaders/voxel.wesl";
}

impl MaterialExtension for VoxelExt {
    /// Only blended surfaces need to integrate water before alpha composition.
    fn specialize(
        _: &MaterialExtensionPipeline,
        descriptor: &mut RenderPipelineDescriptor,
        _: &MeshVertexBufferLayoutRef,
        key: MaterialExtensionKey<Self>,
    ) -> Result<(), SpecializedMeshPipelineError> {
        if key
            .mesh_key
            .intersection(MeshPipelineKey::BLEND_RESERVED_BITS)
            == MeshPipelineKey::BLEND_ALPHA
            && let Some(fragment) = &mut descriptor.fragment
        {
            fragment.shader_defs.push("VOXEL_BLEND".into());
            fragment.shader_defs.push(bevy::shader::ShaderDefVal::UInt(
                "WATER_SCENE_BINDING".into(),
                103,
            ));
        }
        Ok(())
    }

    fn fragment_shader() -> ShaderRef {
        VoxelExt::SHADER.into()
    }

    fn prepass_fragment_shader() -> ShaderRef {
        VoxelExt::PREPASS_SHADER.into()
    }
}

/// Block material: Bevy PBR lighting, fog and shadows, voxel textures.
pub type VoxelMaterial = ExtendedMaterial<StandardMaterial, VoxelExt>;

/// The three shared block materials, one per render layer.
#[derive(Clone, Debug, Resource)]
pub struct VoxelMaterials {
    /// Opaque faces. No alpha test, so the GPU keeps early depth rejection.
    pub solid: Handle<VoxelMaterial>,
    /// Cutout faces such as leaves (alpha-tested).
    pub cutout: Handle<VoxelMaterial>,
    /// Water, glass and other blended faces.
    pub translucent: Handle<VoxelMaterial>,
}

impl VoxelMaterials {
    /// Material drawing faces of the given block render layer.
    #[must_use]
    pub fn for_layer(&self, layer: Layer) -> &Handle<VoxelMaterial> {
        match layer {
            Layer::Opaque => &self.solid,
            Layer::Cutout => &self.cutout,
            Layer::Translucent => &self.translucent,
        }
    }

    /// Creates [`VoxelMaterials`] once the texture array exists.
    pub(crate) fn create(
        mut commands: Commands<'_, '_>,
        textures: Res<'_, BlockTextures>,
        mut buffers: ResMut<'_, Assets<ShaderBuffer>>,
        mut materials: ResMut<'_, Assets<VoxelMaterial>>,
    ) {
        let water = WaterScene::new(&mut buffers);
        let mut make = |alpha_mode| {
            materials.add(VoxelMaterial {
                base: StandardMaterial {
                    // Water and glass share a draw; only water shades its back faces.
                    cull_mode: (alpha_mode != AlphaMode::Blend)
                        .then_some(Face::Back),
                    double_sided: alpha_mode == AlphaMode::Blend,
                    alpha_mode,
                    perceptual_roughness: 1.0,
                    reflectance: 0.1,
                    ..default()
                },
                extension: VoxelExt {
                    array: textures.array.clone(),
                    animations: textures.animations.clone(),
                    water: water.0.clone(),
                },
            })
        };
        let solid = make(AlphaMode::Opaque);
        let cutout = make(AlphaMode::Mask(0.5));
        let translucent = make(AlphaMode::Blend);
        commands.insert_resource(water);
        commands.insert_resource(VoxelMaterials {
            solid,
            cutout,
            translucent,
        });
    }
}
