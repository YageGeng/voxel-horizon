//! Voxel block materials, terrain outside the camera prepass and items inside it:
//! StandardMaterial lighting with the block texture array.

mod item;

use bevy::mesh::{MeshVertexAttribute, MeshVertexBufferLayoutRef};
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
use bevy::shader::{ShaderDefVal, ShaderRef};
use typed_builder::TypedBuilder;
use voxel_assets::BlockTextures;
use voxel_block::Layer;

use crate::lighting::{ColoredLightImage, HeldLightBuffer};
use crate::mesh::PLANT_VERTEX;
use crate::water::WaterNormals;
use crate::water::scene::WaterScene;
use crate::{
    BiomeMap, FogBuffer, HeightMap, PACKED_VERTEX, SkyLight, WeatherMap,
};

pub use item::ItemSurface;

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

/// Light the voxel shaders add beyond Bevy's PBR, compiled in only where the shader options
/// use it: every extra instruction per fragment shows on integrated GPUs under dense foliage.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Reflect, TypedBuilder)]
pub struct VoxelFeatures {
    /// Specialize the direct light response without branching per pixel.
    #[builder(default)]
    pub terrain: crate::TerrainLighting,
    /// Bright texels of emissive textures glow.
    pub emission: bool,
    /// Custom light follows the view's exposure, which eye adaptation and exposure
    /// compensation move away from EV 13.
    pub exposure: bool,
    /// Fog layers beyond the haze and border fog every terrain draws.
    pub fog: FogLayers,
    /// Effects of the water optics path, which runs only in views with a scene color copy.
    pub water: WaterFeatures,
    /// Block light takes its color from the flooded light volume around the eye.
    pub colored_light: bool,
    /// Light sources in the player's hands light their surroundings.
    pub held_light: bool,
    /// Sky light dims only the ambient light and sunlight follows the shadows; without it,
    /// the cheaper old model dims all of a face's sky and sun light by its sky light.
    pub ambient: bool,
    /// The classic game's look in place of every effect: light levels, facing and corner
    /// shading, linear fog and translucent water, with no PBR light.
    #[builder(default)]
    pub classic: bool,
}

impl VoxelFeatures {
    /// The classic game's look in place of every effect, while shaders are off.
    #[must_use]
    pub fn classic() -> Self {
        Self::builder()
            .emission(false)
            .exposure(false)
            .fog(FogLayers {
                cave: false,
                mist: false,
                sun_glow: false,
            })
            .water(WaterFeatures {
                caustics: false,
                ssr_steps: 0,
            })
            .colored_light(false)
            .held_light(false)
            .ambient(false)
            .classic(true)
            .build()
    }
}

impl Default for VoxelFeatures {
    /// Everything on, as standalone scenes without shader options expect.
    fn default() -> Self {
        Self::builder()
            .emission(true)
            .exposure(true)
            .fog(FogLayers::default())
            .water(WaterFeatures::default())
            .colored_light(true)
            .held_light(true)
            .ambient(true)
            .build()
    }
}

/// Effects water surfaces compile in on top of the optics path. That path needs a view with
/// `ScreenSpaceTransmission`, so views without one never run them.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Reflect)]
pub struct WaterFeatures {
    /// Caustics on the bed seen through the surface.
    pub caustics: bool,
    /// Screen-space reflection steps; zero mirrors only the sky.
    pub ssr_steps: u32,
}

impl Default for WaterFeatures {
    /// Everything on, as standalone scenes without shader options expect.
    fn default() -> Self {
        Self {
            caustics: true,
            ssr_steps: crate::WaterReflections::High.steps(),
        }
    }
}

/// Fog layers `apply_fog` compiles in on top of the haze and border fog.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Reflect)]
pub struct FogLayers {
    /// Dark fog in enclosed caves, warm around lamps.
    pub cave: bool,
    /// Morning and night mist.
    pub mist: bool,
    /// Sunlight scattered by haze and mist toward the eye; light shafts replace it.
    pub sun_glow: bool,
}

impl Default for FogLayers {
    /// Every layer, as standalone scenes without shader options expect.
    fn default() -> Self {
        Self {
            cave: true,
            mist: true,
            sun_glow: true,
        }
    }
}

/// The subset of voxel shader settings shared by both terrain representations.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct TerrainFeatures {
    lighting: crate::TerrainLighting,
    fog: FogLayers,
}

impl From<VoxelFeatures> for TerrainFeatures {
    /// Keep local lights, water and item-only effects out of the horizon pipeline key.
    fn from(features: VoxelFeatures) -> Self {
        Self {
            lighting: features.terrain,
            fog: features.fog,
        }
    }
}

impl TerrainFeatures {
    /// Compile the same sunlight response and atmospheric layers on both sides of the terrain boundary.
    pub fn specialize(self, descriptor: &mut RenderPipelineDescriptor) {
        let defs = [
            (self.fog.cave, "VOXEL_CAVE_FOG"),
            (self.fog.mist, "VOXEL_MIST"),
            (self.fog.sun_glow, "VOXEL_SUN_GLOW"),
            (
                self.lighting == crate::TerrainLighting::Lambertian,
                "VOXEL_LAMBERT",
            ),
            (
                self.lighting == crate::TerrainLighting::Ashikhmin,
                "VOXEL_ASHIKHMIN",
            ),
        ];
        VoxelExt::define(
            descriptor,
            defs.into_iter().filter(|&(on, _)| on).map(|(_, def)| def),
        );
    }
}

/// Pipeline specialization key derived from the material extension.
#[repr(C)]
#[derive(Clone, Copy, Eq, Hash, PartialEq)]
pub struct VoxelExtKey {
    debug: DebugView,
    features: VoxelFeatures,
}

impl From<&VoxelExt> for VoxelExtKey {
    /// Only the debug view and the light features change the pipeline; bindings are
    /// per-material data.
    fn from(extension: &VoxelExt) -> Self {
        Self {
            debug: extension.debug,
            features: extension.features,
        }
    }
}

/// Material extension binding the block texture array, its animation
/// table and the face paint palette read by the packed vertex decoder.
///
/// Terrain and items draw into the camera prepass, so the opaque pass shades each pixel once
/// instead of every face behind the nearest, and temporal anti-aliasing gets their motion.
#[derive(
    Asset, AsBindGroup, Clone, Debug, Reflect, typed_builder::TypedBuilder,
)]
#[bind_group_data(VoxelExtKey)]
pub struct VoxelExt {
    /// The first physical page supplies the sampler and the device-specific capacity.
    #[texture(100, dimension = "2d_array")]
    #[sampler(101)]
    pub array: Handle<Image>,
    /// The second binding also serves items and depth or shadow prepasses.
    #[texture(132, dimension = "2d_array")]
    pub extra_array: Handle<Image>,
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
    /// A one-byte biome ID per column and a small palette shared across the whole world.
    #[texture(105)]
    pub biome: Handle<Image>,
    #[texture(106)]
    #[builder(default)]
    pub biome_palette: Handle<Image>,
    /// Haze and border fog applied after lighting: the shared [`FogBuffer`].
    #[storage(107, read_only)]
    #[builder(default)]
    pub fog: Handle<ShaderBuffer>,
    /// Flowing water frames at twice the block edge, like vanilla, kept apart from the block array;
    /// sampled with the block sampler.
    #[texture(108, dimension = "2d_array")]
    #[builder(default)]
    pub fluid: Handle<Image>,
    /// `[frames, frame_ms]` per fluid array layer.
    #[storage(109, read_only)]
    #[builder(default)]
    pub fluid_animations: Handle<ShaderBuffer>,
    /// `[strength, threshold]` per block array layer: the light its bright texels give off.
    #[storage(110, read_only)]
    #[builder(default)]
    pub emission: Handle<ShaderBuffer>,
    /// The sky's light that water scatters: the shared [`SkyLight`].
    #[storage(111, read_only)]
    #[builder(default)]
    pub sky_light: Handle<ShaderBuffer>,
    /// The ripple normal map water optics sample, shared by every voxel material.
    #[texture(112)]
    #[sampler(113)]
    #[builder(default)]
    pub water_normal: Handle<Image>,
    /// Light sources in the player's hands: the shared [`HeldLightBuffer`].
    ///
    /// [`HeldLightBuffer`]: crate::lighting::HeldLightBuffer
    #[storage(114, read_only)]
    #[builder(default)]
    pub held_light: Handle<ShaderBuffer>,
    /// Colored block light flooded around the eye, in texture axes world x, z, y; `None`
    /// binds Bevy's 3D fallback, which colored light ignores while the volume is off.
    #[texture(115, dimension = "3d")]
    #[sampler(116)]
    #[builder(default)]
    pub light_volume: Option<Handle<Image>>,
    /// Where the colored light volume lies: the shared [`ColoredLightImage`] parameters.
    ///
    /// [`ColoredLightImage`]: crate::lighting::ColoredLightImage
    #[storage(117, read_only)]
    #[builder(default)]
    pub light_volume_params: Handle<ShaderBuffer>,
    /// A rolling terrain and canopy height texture, shared with the distant surface.
    #[texture(118)]
    #[sampler(119)]
    #[builder(default, setter(strip_option))]
    pub heights: Option<Handle<Image>>,
    /// A rising shadow ray beyond every loaded blocker cannot darken a later tap.
    #[uniform(133)]
    #[builder(default = i32::MAX)]
    pub shadow_peak: i32,
    /// Raw atlas rows hold both LOD descriptors and RGB voxels with local occlusion.
    #[texture(120)]
    #[builder(default)]
    pub plants: Option<Handle<Image>>,
    /// Opaque, cutout and blended surfaces share the sky's projected weather.
    #[texture(121, dimension = "3d")]
    #[sampler(122)]
    #[builder(default)]
    pub weather: Handle<Image>,
    #[storage(123, read_only)]
    #[builder(default)]
    pub weather_window: Handle<ShaderBuffer>,
    /// The sky and its ground projection must filter the same periodic lattice.
    #[texture(124)]
    #[sampler(125)]
    #[builder(default)]
    pub cloud_noise: Handle<Image>,
    /// Two preintegrated azimuth rows use the cloud noise's repeating sampler.
    #[texture(130)]
    #[builder(default)]
    pub rain: Handle<Image>,
    /// Independent array layers for plain turf, blades and tufts, plus an enable flag.
    #[uniform(131)]
    #[builder(default)]
    pub turf_layers: UVec4,
    /// Triangle debug view; part of the pipeline key, not a binding.
    #[builder(default)]
    pub debug: DebugView,
    /// Light features compiled into the pipeline; part of the pipeline key, not a binding.
    #[builder(default)]
    pub features: VoxelFeatures,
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
        attribute: MeshVertexAttribute,
        prepass: bool,
    ) -> Result<(), SpecializedMeshPipelineError> {
        descriptor.vertex.buffers =
            vec![layout.0.get_layout(&[attribute.at_shader_location(0)])?];
        let mut defs = vec![
            "VERTEX_POSITIONS",
            "VERTEX_UVS",
            "VERTEX_UVS_A",
            "VERTEX_UVS_B",
        ];
        if !prepass {
            defs.extend(["VERTEX_NORMALS", "VERTEX_COLORS"]);
        }
        Self::define(descriptor, defs);
        Ok(())
    }

    /// Adds `defs` to both the vertex and the fragment stage.
    fn define(
        descriptor: &mut RenderPipelineDescriptor,
        defs: impl IntoIterator<Item = &'static str>,
    ) {
        for def in defs {
            descriptor.vertex.shader_defs.push(def.into());
            if let Some(fragment) = &mut descriptor.fragment {
                fragment.shader_defs.push(def.into());
            }
        }
    }

    /// Compiles in the light and fog features the material asks for, in both stages: the
    /// vertex stage reads emission, the fragment stage applies it and the fog.
    fn apply_features(
        descriptor: &mut RenderPipelineDescriptor,
        features: VoxelFeatures,
    ) {
        // Share BRDF and fog selection with distant ground; other effects are voxel-only.
        TerrainFeatures::from(features).specialize(descriptor);
        let defs = [
            (features.emission, "VOXEL_EMISSION"),
            (features.exposure, "VOXEL_EXPOSURE"),
            (features.water.caustics, "VOXEL_WATER_CAUSTICS"),
            (features.colored_light, "VOXEL_COLORED_LIGHT"),
            (features.held_light, "VOXEL_HELD_LIGHT"),
            (features.ambient, "VOXEL_AMBIENT"),
            (features.classic, "VOXEL_CLASSIC"),
        ];
        Self::define(
            descriptor,
            defs.into_iter().filter(|&(on, _)| on).map(|(_, def)| def),
        );
        // Only the fragment stage marches reflections: `@if` reads the flag, the march reads
        // its step count as a constant.
        if features.water.ssr_steps > 0
            && let Some(fragment) = &mut descriptor.fragment
        {
            fragment.shader_defs.push("VOXEL_WATER_SSR".into());
            fragment.shader_defs.push(ShaderDefVal::UInt(
                "VOXEL_WATER_SSR_STEPS".into(),
                features.water.ssr_steps,
            ));
        }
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
        let plant = layout.0.contains(PLANT_VERTEX);
        if plant {
            Self::use_packed_layout(descriptor, layout, PLANT_VERTEX, prepass)?;
            // Rasterize the exit shell only. The voxel traversal finds the visible
            // surface, including when the near plane cuts into the volume.
            descriptor.primitive.cull_mode = Some(Face::Front);
            Self::define(descriptor, ["VOXEL_PLANT"]);
            // The game uses one or four samples. Specialize the optional
            // prepass lookup for those layouts. External views and X-ray
            // debugging can always use the ordinary depth test alone.
            if !prepass
                && key.bind_group_data.debug == DebugView::Off
                && matches!(key.mesh_key.msaa_samples(), 1 | 4)
                && let Some(fragment) = &mut descriptor.fragment
            {
                fragment.shader_defs.push("VOXEL_PLANT_DEPTH".into());
            }
        } else if layout.0.contains(PACKED_VERTEX) {
            Self::use_packed_layout(
                descriptor,
                layout,
                PACKED_VERTEX,
                prepass,
            )?;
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
        // Depth, motion vectors and directional shadow maps must bend the
        // same cutout geometry as the visible pass.
        if !plant && key.mesh_key.contains(MeshPipelineKey::MAY_DISCARD) {
            descriptor.vertex.shader_defs.push("VOXEL_WIND".into());
        }
        if !prepass {
            Self::apply_debug_view(descriptor, key.bind_group_data.debug);
            Self::apply_features(descriptor, key.bind_group_data.features);
            // Terrain and plants supply their own surface normals. The
            // transmission marker only requests a copy of the opaque scene,
            // so skip the additional PBR transmission samples.
            if let Some(fragment) = &mut descriptor.fragment {
                fragment.shader_defs.retain(|def| {
                    !matches!(
                        def,
                        ShaderDefVal::Bool(name, _) if [
                            "LOAD_PREPASS_NORMALS",
                            "STANDARD_MATERIAL_SPECULAR_TRANSMISSION",
                            "STANDARD_MATERIAL_DIFFUSE_OR_SPECULAR_TRANSMISSION",
                        ]
                        .contains(&name.as_ref())
                    )
                });
            }
            // Volumes and ordinary leaf cutouts share the same backlighting.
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
            // Only blended meshes interpolate the water current and its foam mask.
            descriptor.vertex.shader_defs.push("VOXEL_BLEND".into());
            fragment.shader_defs.push("VOXEL_BLEND".into());
            fragment
                .shader_defs
                .push(ShaderDefVal::UInt("WATER_SCENE_BINDING".into(), 103));
        }
        Ok(())
    }

    /// Decodes the packed vertex for the forward pass.
    fn vertex_shader() -> ShaderRef {
        Self::VERTEX_SHADER.into()
    }

    /// Decodes the packed vertex for prepass and shadow passes.
    fn prepass_vertex_shader() -> ShaderRef {
        Self::VERTEX_SHADER.into()
    }

    /// Forward fragment shader.
    fn fragment_shader() -> ShaderRef {
        Self::SHADER.into()
    }

    /// Prepass and shadow fragment shader.
    fn prepass_fragment_shader() -> ShaderRef {
        Self::PREPASS_SHADER.into()
    }
}

/// The voxel material of terrain and items: Bevy PBR lighting, fog and shadows with voxel
/// textures.
pub type VoxelMaterial = ExtendedMaterial<StandardMaterial, VoxelExt>;

/// Shared terrain, plant and item materials. The default
/// holds placeholder handles, for apps that build item models without rendering them.
#[derive(Clone, Debug, Default, Resource, TypedBuilder)]
pub struct VoxelMaterials {
    /// Opaque faces. No alpha test, so the GPU keeps early depth rejection.
    pub solid: Handle<VoxelMaterial>,
    /// Cutout faces such as leaves (alpha-tested).
    pub cutout: Handle<VoxelMaterial>,
    /// Plant proxies alone require the voxel atlas to be ready on the GPU.
    pub plants: Handle<VoxelMaterial>,
    /// Water, glass and other blended faces.
    pub translucent: Handle<VoxelMaterial>,
}

impl VoxelMaterials {
    /// Keep the cutout pipeline's conservative bound in sync with the horizon
    /// without rebuilding materials for individual tile uploads below the peak.
    pub(crate) fn follow_peak(
        materials: Res<'_, Self>,
        heights: Res<'_, HeightMap>,
        mut assets: ResMut<'_, Assets<VoxelMaterial>>,
    ) {
        let peak = heights.peak();
        if assets
            .get(&materials.cutout)
            .is_some_and(|m| m.extension.shadow_peak != peak)
            && let Some(mut material) = assets.get_mut(&materials.cutout)
        {
            material.extension.shadow_peak = peak;
        }
    }

    /// Material drawing faces of the given block render layer.
    #[must_use]
    pub fn for_layer(&self, layer: Layer) -> &Handle<VoxelMaterial> {
        match layer {
            Layer::Opaque => &self.solid,
            Layer::Cutout => &self.cutout,
            Layer::Translucent => &self.translucent,
        }
    }

    /// All materials sharing the terrain lighting and debug settings.
    fn all(&self) -> [&Handle<VoxelMaterial>; 4] {
        [&self.solid, &self.cutout, &self.plants, &self.translucent]
    }

    /// Compiles all materials with `features`, leaving unchanged ones alone so their
    /// pipelines are not re-specialized.
    pub fn set_features(
        &self,
        assets: &mut Assets<VoxelMaterial>,
        features: VoxelFeatures,
    ) {
        for handle in self.all() {
            let unchanged = assets
                .get(handle)
                .is_none_or(|m| m.extension.features == features);
            if !unchanged && let Some(mut material) = assets.get_mut(handle) {
                material.extension.features = features;
            }
        }
    }

    /// Binds the colored light `image` to all materials, or the fallback while none.
    pub(crate) fn set_light_volume(
        &self,
        assets: &mut Assets<VoxelMaterial>,
        image: Option<Handle<Image>>,
    ) {
        for handle in self.all() {
            if let Some(mut material) = assets.get_mut(handle) {
                material.extension.light_volume = image.clone();
            }
        }
    }
}

/// The bindings every voxel material of a content pack shares.
#[derive(typed_builder::TypedBuilder)]
struct VoxelBindings<'a> {
    textures: &'a BlockTextures,
    water: &'a WaterScene,
    biome: &'a BiomeMap,
    heights: &'a HeightMap,
    fog: &'a FogBuffer,
    sky: &'a SkyLight,
    weather: &'a WeatherMap,
    normals: &'a WaterNormals,
    held: &'a HeldLightBuffer,
    light_volume: &'a ColoredLightImage,
}

impl VoxelBindings<'_> {
    /// A voxel material for faces blended with `alpha_mode`.
    fn material(&self, alpha_mode: AlphaMode) -> VoxelMaterial {
        let textures = self.textures;
        ExtendedMaterial {
            base: StandardMaterial {
                // Water and glass share a draw; only water shades its back faces.
                cull_mode: (alpha_mode != AlphaMode::Blend)
                    .then_some(Face::Back),
                double_sided: alpha_mode == AlphaMode::Blend,
                alpha_mode,
                // Routes translucent faces into the transmissive phase, after Bevy copies the
                // opaque scene for water optics. Views without `ScreenSpaceTransmission` put
                // them back in the transparent phase by alpha mode, so the low preset is
                // unchanged. It must stay on: a view with the copy would otherwise draw water
                // in the transparent phase, reading an all-zero fallback copy. The smallest
                // positive value leaves `1 - specular_transmission` exactly 1.
                specular_transmission: if alpha_mode == AlphaMode::Blend {
                    f32::MIN_POSITIVE
                } else {
                    0.0
                },
                perceptual_roughness: 1.0,
                reflectance: 0.1,
                ..default()
            },
            extension: VoxelExt::builder()
                .array(textures.array.clone())
                .extra_array(textures.extra().clone())
                // Optional decorations may be missing or non-contiguous in a resource pack.
                .turf_layers(textures.turf_layers())
                .animations(textures.animations.clone())
                .emission(textures.emission.clone())
                .water(self.water.0.clone())
                .fog(self.fog.0.clone())
                .sky_light(self.sky.0.clone())
                .weather(self.weather.image.clone())
                .weather_window(self.weather.params.clone())
                .cloud_noise(self.weather.noise.clone())
                .rain(self.weather.rain.clone())
                .held_light(self.held.0.clone())
                .light_volume(self.light_volume.image.clone())
                .light_volume_params(self.light_volume.params.clone())
                .water_normal(self.normals.0.clone())
                .paints(textures.paints.clone())
                .biome(self.biome.image.clone())
                .heights(self.heights.image.clone())
                .biome_palette(self.biome.palette.clone())
                .fluid(textures.fluid_array.clone())
                .fluid_animations(textures.fluid_animations.clone())
                .build(),
        }
    }

    /// Isolate the plant atlas from all conventional alpha-tested faces.
    fn layers(&self, assets: &mut Assets<VoxelMaterial>) -> VoxelMaterials {
        let mut plants = self.material(AlphaMode::Mask(0.5));
        plants.extension.plants = self.textures.plants.clone();
        VoxelMaterials::builder()
            .solid(assets.add(self.material(AlphaMode::Opaque)))
            .cutout(assets.add(self.material(AlphaMode::Mask(0.5))))
            .plants(assets.add(plants))
            .translucent(assets.add(self.material(AlphaMode::Blend)))
            .build()
    }
}

impl VoxelMaterials {
    /// Creates [`VoxelMaterials`] once the texture array exists.
    pub(crate) fn create(
        mut commands: Commands<'_, '_>,
        // Bind existing shared textures before allocating any world-specific buffers.
        (textures, weather): (Res<'_, BlockTextures>, Res<'_, WeatherMap>),
        mut buffers: ResMut<'_, Assets<ShaderBuffer>>,
        mut images: ResMut<'_, Assets<Image>>,
        mut materials: ResMut<'_, Assets<VoxelMaterial>>,
        assets: Res<'_, AssetServer>,
    ) {
        let water = WaterScene::new(&mut buffers);
        let biome = BiomeMap::new(&mut images);
        let heights = HeightMap::new(&mut images);
        let fog = FogBuffer::new(&mut buffers);
        let sky = SkyLight::new(&mut buffers);
        let normals = WaterNormals(assets.load(WaterNormals::PATH));
        let held = HeldLightBuffer::new(&mut buffers);
        let light_volume = ColoredLightImage::new(&mut buffers);
        let bindings = VoxelBindings::builder()
            .textures(&textures)
            .water(&water)
            .biome(&biome)
            .heights(&heights)
            .fog(&fog)
            .sky(&sky)
            .weather(&weather)
            .normals(&normals)
            .held(&held)
            .light_volume(&light_volume)
            .build();
        commands.insert_resource(bindings.layers(&mut materials));
        commands.insert_resource(water);
        commands.insert_resource(biome);
        commands.insert_resource(heights);
        commands.insert_resource(fog);
        commands.insert_resource(sky);
        commands.insert_resource(normals);
        commands.insert_resource(held);
        commands.insert_resource(light_volume);
    }

    /// Advances all voxel materials to the next [`DebugView`]; pipelines re-specialize on change.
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
        for handle in materials.all() {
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
            // Single-page packs reuse the same handle.
            .extra_array(Handle::default())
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
