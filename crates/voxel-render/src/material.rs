//! The voxel material: StandardMaterial lighting with an array texture.

use bevy::mesh::MeshVertexBufferLayoutRef;
use bevy::pbr::{
    ExtendedMaterial, MaterialExtension, MaterialExtensionKey,
    MaterialExtensionPipeline, MeshPipelineKey,
};
use bevy::prelude::*;
use bevy::render::render_resource::{
    AsBindGroup, CompareFunction, Face, PolygonMode, RenderPipelineDescriptor,
    SpecializedMeshPipelineError,
};
use bevy::render::renderer::RenderDevice;
use bevy::render::settings::WgpuFeatures;
use bevy::render::storage::ShaderBuffer;
use bevy::shader::ShaderRef;
use voxel_assets::BlockTextures;
use voxel_block::Layer;

use crate::water::scene::WaterScene;
use crate::{BiomeMap, PACKED_VERTEX, TerrainFog};

/// Debug rendering of voxel triangles, cycled with F6.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq, Reflect)]
pub enum DebugView {
    /// Normal shaded surfaces.
    #[default]
    Off,
    /// Triangle edges only, depth-tested.
    Lines,
    /// Triangle edges that ignore occlusion, so hidden submitted triangles show too.
    XRay,
}

impl DebugView {
    /// The next view in the F6 cycle.
    #[must_use]
    pub fn next(self) -> Self {
        match self {
            Self::Off => Self::Lines,
            Self::Lines => Self::XRay,
            Self::XRay => Self::Off,
        }
    }
}

/// Pipeline specialization key derived from the material extension.
#[repr(C)]
#[derive(Clone, Copy, Eq, Hash, PartialEq)]
pub struct VoxelExtKey {
    debug: DebugView,
}

impl From<&VoxelExt> for VoxelExtKey {
    /// Only the debug view changes the pipeline; bindings are per-material data.
    fn from(extension: &VoxelExt) -> Self {
        Self {
            debug: extension.debug,
        }
    }
}

/// Material extension binding the block texture array, its animation
/// table and the face paint palette read by the packed vertex decoder.
#[derive(
    Asset, AsBindGroup, Clone, Debug, Reflect, typed_builder::TypedBuilder,
)]
#[bind_group_data(VoxelExtKey)]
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
    /// Packed `FacePaint` entries indexed by each vertex's palette field; read in the vertex stage.
    #[storage(104, read_only)]
    pub paints: Handle<ShaderBuffer>,
    /// [`BiomeMap`] colors that biome-tinted terrain samples in the vertex stage, and water in
    /// the fragment stage.
    #[texture(105, dimension = "2d_array")]
    #[sampler(106)]
    pub biome: Handle<Image>,
    /// Haze and border fog applied after lighting.
    #[uniform(107)]
    #[builder(default)]
    pub fog: TerrainFog,
    /// Flowing water frames at twice the block edge, like vanilla, kept apart from the block array;
    /// sampled with the block sampler.
    #[texture(108, dimension = "2d_array")]
    #[builder(default)]
    pub fluid: Handle<Image>,
    /// `[frames, frame_ms]` per fluid array layer.
    #[storage(109, read_only)]
    #[builder(default)]
    pub fluid_animations: Handle<ShaderBuffer>,
    /// Triangle debug view; part of the pipeline key, not a binding.
    #[builder(default)]
    pub debug: DebugView,
}

impl VoxelExt {
    /// Prepass and shadow shader: alpha-tests cutout texels.
    const PREPASS_SHADER: &str = "shaders/voxel_prepass.wesl";

    /// Forward fragment shader: picks the array layer and animation frame.
    const SHADER: &str = "shaders/voxel.wesl";

    /// Shared vertex entry keeps texture interpolation consistent across passes.
    const VERTEX_SHADER: &str = "shaders/voxel_vertex.wesl";

    /// Points the pipeline at the single packed attribute and restores the defines Bevy
    /// derives from standard attributes, which a packed mesh does not have.
    fn use_packed_layout(
        descriptor: &mut RenderPipelineDescriptor,
        layout: &MeshVertexBufferLayoutRef,
        prepass: bool,
    ) -> Result<(), SpecializedMeshPipelineError> {
        descriptor.vertex.buffers = vec![
            layout
                .0
                .get_layout(&[PACKED_VERTEX.at_shader_location(0)])?,
        ];
        let mut defs = vec![
            "VERTEX_POSITIONS",
            "VERTEX_UVS",
            "VERTEX_UVS_A",
            "VERTEX_UVS_B",
        ];
        if !prepass {
            defs.extend(["VERTEX_NORMALS", "VERTEX_COLORS"]);
        }
        for def in defs {
            descriptor.vertex.shader_defs.push(def.into());
            if let Some(fragment) = &mut descriptor.fragment {
                fragment.shader_defs.push(def.into());
            }
        }
        Ok(())
    }

    /// Draws triangle edges for the main pass; x-ray also ignores occlusion. Depth is still
    /// written so the sky and fog that follow cannot paint over the lines.
    fn apply_debug_view(
        descriptor: &mut RenderPipelineDescriptor,
        view: DebugView,
    ) {
        if view == DebugView::Off {
            return;
        }
        descriptor.primitive.polygon_mode = PolygonMode::Line;
        if view == DebugView::XRay
            && let Some(depth) = &mut descriptor.depth_stencil
        {
            depth.depth_compare = Some(CompareFunction::Always);
        }
    }
}

impl MaterialExtension for VoxelExt {
    /// Only blended surfaces need to integrate water before alpha composition.
    fn specialize(
        _: &MaterialExtensionPipeline,
        descriptor: &mut RenderPipelineDescriptor,
        layout: &MeshVertexBufferLayoutRef,
        key: MaterialExtensionKey<Self>,
    ) -> Result<(), SpecializedMeshPipelineError> {
        // Prepass and shadow pipelines share this hook; only the main pass draws debug lines.
        let prepass = descriptor
            .vertex
            .shader_defs
            .contains(&"PREPASS_PIPELINE".into());
        if layout.0.contains(PACKED_VERTEX) {
            Self::use_packed_layout(descriptor, layout, prepass)?;
        } else {
            // The editable API exposes standard Bevy streams, including optional per-vertex paint.
            let mut attributes = vec![
                Mesh::ATTRIBUTE_POSITION.at_shader_location(0),
                Mesh::ATTRIBUTE_NORMAL.at_shader_location(1),
                Mesh::ATTRIBUTE_UV_0.at_shader_location(2),
                Mesh::ATTRIBUTE_UV_1.at_shader_location(3),
            ];
            if layout.0.contains(Mesh::ATTRIBUTE_COLOR) {
                attributes.push(Mesh::ATTRIBUTE_COLOR.at_shader_location(4));
                descriptor.vertex.shader_defs.push("EDITABLE_PAINT".into());
            }
            descriptor.vertex.shader_defs.push("EDITABLE_VOXEL".into());
            descriptor.vertex.buffers = vec![layout.0.get_layout(&attributes)?];
        }
        if !prepass {
            Self::apply_debug_view(descriptor, key.bind_group_data.debug);
            // Terrain skips the prepass, so a normal prepass holds no terrain normals.
            if let Some(fragment) = &mut descriptor.fragment {
                fragment
                    .shader_defs
                    .retain(|def| *def != "LOAD_PREPASS_NORMALS".into());
            }
            // shortcut: every cutout block is a plant today, so the whole cutout layer lets
            // sunlight through like leaves; give blocks their own flag once a cutout block
            // that is not a plant arrives.
            if key.mesh_key.contains(MeshPipelineKey::MAY_DISCARD)
                && let Some(fragment) = &mut descriptor.fragment
            {
                fragment.shader_defs.push("VOXEL_FOLIAGE".into());
            }
        }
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

    /// Decodes the packed vertex for the forward pass.
    fn vertex_shader() -> ShaderRef {
        VoxelExt::VERTEX_SHADER.into()
    }

    /// Decodes the packed vertex for prepass and shadow passes.
    fn prepass_vertex_shader() -> ShaderRef {
        VoxelExt::VERTEX_SHADER.into()
    }

    fn fragment_shader() -> ShaderRef {
        VoxelExt::SHADER.into()
    }

    fn prepass_fragment_shader() -> ShaderRef {
        VoxelExt::PREPASS_SHADER.into()
    }

    /// Keeps terrain out of the camera prepass. Water reads terrain depth copied after the
    /// opaque pass instead, which on integrated GPUs costs far less than drawing all terrain
    /// twice; shadows still use the prepass shaders.
    fn enable_prepass() -> bool {
        false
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
        mut images: ResMut<'_, Assets<Image>>,
        mut materials: ResMut<'_, Assets<VoxelMaterial>>,
    ) {
        let water = WaterScene::new(&mut buffers);
        let biome = BiomeMap::new(&mut images);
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
                extension: VoxelExt::builder()
                    .array(textures.array.clone())
                    .animations(textures.animations.clone())
                    .water(water.0.clone())
                    .paints(textures.paints.clone())
                    .biome(biome.image.clone())
                    .fluid(textures.fluid_array.clone())
                    .fluid_animations(textures.fluid_animations.clone())
                    .build(),
            })
        };
        let solid = make(AlphaMode::Opaque);
        let cutout = make(AlphaMode::Mask(0.5));
        let translucent = make(AlphaMode::Blend);
        commands.insert_resource(water);
        commands.insert_resource(biome);
        commands.insert_resource(VoxelMaterials {
            solid,
            cutout,
            translucent,
        });
    }

    /// Gives all three voxel materials `fog`, rebuilding their bind groups.
    pub fn set_fog(&self, assets: &mut Assets<VoxelMaterial>, fog: TerrainFog) {
        for handle in [&self.solid, &self.cutout, &self.translucent] {
            if let Some(mut material) = assets.get_mut(handle) {
                material.extension.fog = fog;
            }
        }
    }

    /// Advances all three voxel materials to the next [`DebugView`]; pipelines re-specialize on change.
    pub fn cycle_debug_view(
        materials: Res<'_, Self>,
        mut assets: ResMut<'_, Assets<VoxelMaterial>>,
        device: Option<Res<'_, RenderDevice>>,
        mut warned: Local<'_, bool>,
    ) {
        if !device.is_some_and(|d| {
            d.features().contains(WgpuFeatures::POLYGON_MODE_LINE)
        }) {
            if !std::mem::replace(&mut *warned, true) {
                tracing::warn!(
                    "voxel debug view unavailable: the GPU cannot draw polygon lines"
                );
            }
            return;
        }
        let view = assets
            .get(&materials.solid)
            .map_or(DebugView::Off, |m| m.extension.debug)
            .next();
        for handle in
            [&materials.solid, &materials.cutout, &materials.translucent]
        {
            if let Some(mut material) = assets.get_mut(handle) {
                material.extension.debug = view;
            }
        }
        tracing::info!("voxel debug view {:?}", view);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The extension is built through its builder; the debug view defaults to normal shading.
    #[test]
    fn voxel_ext_builder_defaults_to_shaded_view() {
        let extension = VoxelExt::builder()
            .array(Handle::default())
            .animations(Handle::default())
            .biome(Handle::default())
            .water(Handle::default())
            .paints(Handle::default())
            .build();
        assert_eq!(extension.debug, DebugView::Off);
    }

    /// F6 steps through lines and x-ray before returning to normal shading.
    #[test]
    fn debug_view_cycles() {
        assert_eq!(DebugView::Off.next(), DebugView::Lines);
        assert_eq!(DebugView::Lines.next(), DebugView::XRay);
        assert_eq!(DebugView::XRay.next(), DebugView::Off);
    }
}
