//! Shared Hanabi surface data for fragments of authored block models.
use std::borrow::Cow;
use std::collections::HashMap;
use std::time::Instant;

use bevy::asset::RenderAssetUsages;
use bevy::color::ColorToPacked;
use bevy::light::SunDisk;
use bevy::mesh::{Indices, PrimitiveTopology};
use bevy::prelude::*;
use bevy::render::render_resource::{
    Extent3d, TextureDimension, TextureFormat,
};
use bevy_hanabi::{
    Attribute, BoxedModifier, EvalContext, ExprError, Modifier,
    ModifierContext, Module, RenderContext, RenderModifier, ShaderWriter,
};
use voxel_assets::{BlockTextures, Blocks};
use voxel_block::{BakedFace, BlockId, BlockRegistry, BlockState, Paint};
use voxel_render::{CameraEnvironment, DayTime};

/// One immutable texture of face records and eligible texels, plus lazy geometry by state.
#[derive(Default, Resource)]
pub(super) struct DebrisSurfaces {
    pack: Option<PackSurface>,
    meshes: HashMap<BlockId, Handle<Mesh>>,
}

/// Pack-local texture and offsets shared by all effects, regardless of the emitting model.
struct PackSurface {
    image: Handle<Image>,
    states: Vec<StateSurface>,
}

/// Face records in model order; every face uses the same per-state list of valid texels.
struct StateSurface {
    faces: Vec<u32>,
    coverage: Option<u32>,
}

/// Words are encoded as little-endian RGBA8 so ordinary Hanabi material slots can read them.
#[derive(Default)]
struct SurfaceTable {
    words: Vec<u32>,
    faces: HashMap<[u32; 12], u32>,
}

impl SurfaceTable {
    /// Word offset of the full-night ambient RGB that starts every table.
    const NIGHT: u32 = 0;
    /// Word offset of the sun disk's angular size.
    const DISK: u32 = 3;
    /// Word offset of the transmittance colours, from the horizon to the zenith.
    const SKY: u32 = 4;
    /// Elevation steps between those colours; there is one colour more.
    const SKY_STEPS: u32 = 64;

    /// The sky header's layout as WGSL constants for the surface shader.
    fn sky_layout() -> String {
        format!(
            "const SURFACE_NIGHT: u32 = {}u;\nconst SURFACE_DISK: u32 = {}u;\nconst SURFACE_SKY: u32 = {}u;\nconst SURFACE_SKY_STEPS: u32 = {}u;\n",
            Self::NIGHT,
            Self::DISK,
            Self::SKY,
            Self::SKY_STEPS
        )
    }

    /// Bakes the ground row of the game's transmittance LUT once for all particle draws.
    fn with_sky() -> Self {
        let atmosphere = CameraEnvironment::atmosphere(Handle::default());
        let medium = CameraEnvironment::medium();
        let radius = atmosphere.inner_radius;
        let height = atmosphere.outer_radius - radius;
        let samples =
            bevy::pbr::AtmosphereSettings::default().transmittance_lut_samples;
        // Use the same extinction terms and midpoint ray sampling as Bevy's transmittance_lut.wesl.
        let optical_depth = |mu: f32| {
            let projected = radius * mu;
            let exit = (projected * projected
                + height * (height + 2. * radius))
                .sqrt()
                - projected;
            let step = exit / samples as f32;
            let mut depth = Vec3::ZERO;
            for sample in 0..samples {
                let t = step * (sample as f32 + 0.5);
                let r = (radius * radius + t * (t + 2. * projected)).sqrt();
                let p = (1. - (r - radius) / height).clamp(0., 1.);
                for term in &medium.terms {
                    let dt = if sample == 0 { step * 0.5 } else { step };
                    depth += (term.absorption + term.scattering)
                        * (term.falloff.sample(p) * dt);
                }
            }
            depth
        };
        // As in voxel_sun::daylight, divide by the same atmosphere's overhead transmittance.
        // Store a colour per solar elevation so an emitter needs just its direction and night factor.
        let zenith = optical_depth(1.);
        let mut words =
            Vec::from(DayTime::NIGHT_AMBIENT.to_array().map(f32::to_bits));
        debug_assert_eq!(words.len(), Self::DISK as usize);
        words.push(SunDisk::EARTH.angular_size.to_bits());
        debug_assert_eq!(words.len(), Self::SKY as usize);
        for i in 0..=Self::SKY_STEPS {
            let color = (zenith
                - optical_depth(i as f32 / Self::SKY_STEPS as f32))
            .exp()
            .clamp(Vec3::ZERO, Vec3::ONE);
            words.push(u32::from_le_bytes(
                LinearRgba::rgb(color.x, color.y, color.z).to_u8_array(),
            ));
        }
        Self {
            words,
            ..Self::default()
        }
    }

    /// Interns a face's exact UV corners, paint and animation, independent of its geometry.
    fn face(
        &mut self,
        face: &BakedFace,
        paint: &Paint,
        animation: [u32; 2],
    ) -> u32 {
        let mut record = [0; 12];
        record[..4].copy_from_slice(&[
            u32::from(face.texture.base_layer),
            paint.packed(),
            animation[0],
            animation[1],
        ]);
        for (slot, uv) in
            record[4..].as_chunks_mut::<2>().0.iter_mut().zip(face.uvs)
        {
            slot.copy_from_slice(&[uv.x.to_bits(), uv.y.to_bits()]);
        }
        *self.faces.entry(record).or_insert_with(|| {
            // Reserve the low two address bits for the mesh vertex's quad corner.
            self.words.resize(self.words.len().next_multiple_of(4), 0);
            let offset = self.words.len() as u32;
            self.words.extend(record);
            offset
        })
    }

    /// Encodes one parameter-space texel list, eliding its entries for a completely opaque model.
    fn coverage(&mut self, texels: &[u16], edge: u32) -> Option<u32> {
        if texels.is_empty() {
            return None;
        }
        let offset = self.words.len() as u32;
        let count = texels.len() as u32;
        if count == edge * edge {
            self.words.push(count | (1 << 31));
        } else {
            self.words.push(count);
            self.words.extend(texels.iter().copied().map(u32::from));
        }
        Some(offset)
    }
}

impl PackSurface {
    /// Builds one material lookup texture per content pack so simultaneous emitters share bindings.
    fn bake(
        registry: &BlockRegistry,
        textures: &BlockTextures,
        images: &mut Assets<Image>,
    ) -> Self {
        let start = Instant::now();
        let mut table = SurfaceTable::with_sky();
        let mut coverage_by_faces = HashMap::new();
        let mut coverage_by_texels = HashMap::new();
        let mut states = Vec::with_capacity(registry.state_count());
        for state in 0..registry.state_count() {
            let model = registry.state(BlockId(state as u16));
            let mut faces = Vec::new();
            model.for_each_face_group(IVec3::ZERO, |group| {
                for face in group {
                    let paint = registry
                        .paints()
                        .get(usize::from(face.paint.index()))
                        .expect(
                            "baked face paint belongs to its registry palette",
                        );
                    let animation = textures
                        .layer_animations
                        .get(usize::from(face.texture.base_layer))
                        .copied()
                        .unwrap_or([1, 1]);
                    faces.push(table.face(face, paint, animation));
                }
            });
            // Connected models often repeat the same painted faces in very different geometry.
            let mut unique = faces.clone();
            unique.sort_unstable();
            unique.dedup();
            let coverage =
                *coverage_by_faces.entry(unique).or_insert_with(|| {
                    let texels = textures.opaque.covering(model);
                    if let Some(existing) = coverage_by_texels.get(&texels) {
                        return *existing;
                    }
                    let address =
                        table.coverage(&texels, textures.opaque.edge());
                    coverage_by_texels.insert(texels, address);
                    address
                });
            states.push(StateSurface { faces, coverage });
        }
        let width = table.words.len().clamp(1, 2048);
        let height = table.words.len().div_ceil(width).max(1);
        let count = table.words.len();
        table.words.resize(width * height, 0);
        let bytes =
            table.words.into_iter().flat_map(u32::to_le_bytes).collect();
        let image = Image::new(
            Extent3d {
                width: width as u32,
                height: height as u32,
                depth_or_array_layers: 1,
            },
            TextureDimension::D2,
            bytes,
            TextureFormat::Rgba8Unorm,
            RenderAssetUsages::RENDER_WORLD,
        );
        tracing::debug!(
            "built particle surface table for {} states with {} words in {:?}",
            states.len(),
            count,
            start.elapsed()
        );
        Self {
            image: images.add(image),
            states,
        }
    }
}

impl StateSurface {
    /// Recreates the original centered model with Hanabi's standard attributes and one face-table address per vertex.
    fn mesh(&self, state: &BlockState, coverage: u32) -> Mesh {
        let mut positions = Vec::with_capacity(self.faces.len() * 4);
        let mut normals = Vec::with_capacity(positions.capacity());
        let mut uv = Vec::with_capacity(positions.capacity());
        let mut indices = Vec::with_capacity(self.faces.len() * 6);
        let mut records = self.faces.iter();
        state.for_each_face_group(IVec3::ZERO, |group| {
            for face in group {
                let record = *records
                    .next()
                    .expect("surface and model use the same face order");
                let base = positions.len() as u32;
                for (corner, point) in face.corners.iter().enumerate() {
                    positions.push((*point - Vec3::splat(0.5)).to_array());
                    normals.push(face.normal.to_array());
                    uv.push([(record + corner as u32) as f32, coverage as f32]);
                }
                indices.extend([
                    base,
                    base + 1,
                    base + 2,
                    base,
                    base + 2,
                    base + 3,
                ]);
            }
        });
        Mesh::new(
            PrimitiveTopology::TriangleList,
            RenderAssetUsages::RENDER_WORLD,
        )
        .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, positions)
        .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, normals)
        .with_inserted_attribute(Mesh::ATTRIBUTE_UV_0, uv)
        .with_inserted_indices(Indices::U32(indices))
    }
}

impl DebrisSurfaces {
    /// Bakes the pack's surface table ahead of the first burst.
    pub(super) fn prepare(
        &mut self,
        blocks: &Blocks,
        textures: &BlockTextures,
        images: &mut Assets<Image>,
    ) {
        self.pack.get_or_insert_with(|| {
            PackSurface::bake(&blocks.0, textures, images)
        });
    }

    /// Resolves the mesh and pack lookup image for one burst; fully transparent models have no effect.
    pub(super) fn get(
        &mut self,
        state: BlockId,
        blocks: &Blocks,
        textures: &BlockTextures,
        images: &mut Assets<Image>,
        meshes: &mut Assets<Mesh>,
    ) -> Option<(Handle<Mesh>, Handle<Image>)> {
        let pack = self.pack.get_or_insert_with(|| {
            PackSurface::bake(&blocks.0, textures, images)
        });
        let surface = pack.states.get(usize::from(state.0))?;
        let coverage = surface.coverage?;
        let mesh = self.meshes.entry(state).or_insert_with(|| {
            meshes.add(surface.mesh(blocks.0.state(state), coverage))
        });
        Some((mesh.clone(), pack.image.clone()))
    }
}

/// Shades each particle face with its authored texel, biome paint and two voxel-light channels.
#[derive(Clone, Copy, Debug, Reflect)]
pub(super) struct SurfaceModifier;

impl SurfaceModifier {
    /// Sun direction and moonlit ambient strength from the world clock, with neutral noon for standalone scenes.
    pub(super) fn sunlight(time: Option<&DayTime>) -> Vec4 {
        time.map_or(Vec3::Y.extend(0.), |time| {
            (time.sky_rotation() * Vec3::Y).extend(time.night())
        })
    }
}

impl Modifier for SurfaceModifier {
    /// Surfaces only consume simulation data at draw time.
    fn context(&self) -> ModifierContext {
        ModifierContext::Render
    }

    /// Provides the rendering downcast Hanabi requires.
    fn as_render(&self) -> Option<&dyn RenderModifier> {
        Some(self)
    }

    /// Provides the mutable rendering downcast Hanabi requires.
    fn as_render_mut(&mut self) -> Option<&mut dyn RenderModifier> {
        Some(self)
    }

    /// Transfers an owned surface into Hanabi's renderer.
    fn into_boxed_render(self: Box<Self>) -> Option<Box<dyn RenderModifier>> {
        Some(self)
    }

    /// The light byte, persistent random seed and sun sample live with the particle.
    fn attributes(&self) -> Cow<'_, [Attribute]> {
        Cow::Borrowed(&[Attribute::U32_0, Attribute::U32_1, Attribute::F32X4_0])
    }

    /// Copies this stateless material description when an effect is cloned.
    fn boxed_clone(&self) -> BoxedModifier {
        Box::new(*self)
    }

    /// Rejects attempts to apply the surface in a compute stage.
    fn apply(
        &self,
        _: &mut Module,
        context: &mut ShaderWriter<'_>,
    ) -> Result<(), ExprError> {
        Err(ExprError::InvalidModifierContext(
            context.modifier_context(),
            ModifierContext::Render,
            "debris surface",
        ))
    }
}

impl RenderModifier for SurfaceModifier {
    /// Copies the render modifier when a particle asset is cloned.
    fn boxed_render_clone(&self) -> Box<dyn RenderModifier> {
        Box::new(*self)
    }

    /// Exposes the simulation-independent modifier interface to Hanabi.
    fn as_modifier(&self) -> &dyn Modifier {
        self
    }

    /// Inserts WESL into the Hanabi vertex and fragment stages with the standard mesh inputs.
    fn apply_render(
        &self,
        _: &mut Module,
        context: &mut RenderContext<'_>,
    ) -> Result<(), ExprError> {
        context.set_needs_uv();
        context.set_needs_normal();
        context.render_extra.push_str(&SurfaceTable::sky_layout());
        context.render_extra.push_str(include_str!(
            "../../../../assets/shaders/particle_surface.wesl"
        ));
        context.vertex_code.push_str(include_str!(
            "../../../../assets/shaders/particle_surface_vertex.wesl"
        ));
        context.fragment_code.push_str(include_str!(
            "../../../../assets/shaders/particle_surface_fragment.wesl"
        ));
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    /// Empty models suppress the burst; dense and sparse candidates remain distinguishable on the GPU.
    #[test]
    fn coverage_encodes_only_visible_texels() {
        let mut table = SurfaceTable::default();
        assert_eq!(table.coverage(&[], 2), None);
        assert_eq!(table.coverage(&[0, 1, 2, 3], 2), Some(0));
        assert_eq!(table.coverage(&[1, 3], 2), Some(1));
        assert_eq!(table.words, [0x8000_0004, 2, 1, 3]);
    }

    /// Hanabi receives the offset model quad, its normal and distinct per-corner lookup addresses.
    #[test]
    fn model_mesh_keeps_shape_and_surface_coordinates() {
        use bevy::mesh::VertexAttributeValues;
        let normal = Vec3::Z;
        let face = BakedFace::builder()
            .corners([
                Vec3::Y * 0.5,
                Vec3::new(1., 0.5, 0.),
                Vec3::X + Vec3::Y,
                Vec3::Y,
            ])
            .uvs([Vec2::ZERO, Vec2::X, Vec2::ONE, Vec2::Y])
            .normal(normal)
            .texture(voxel_block::TextureRef { base_layer: 0 })
            .build();
        let model = BlockState::builder().block(1).faces(vec![face]).build();
        let surface = StateSurface {
            faces: vec![24],
            coverage: Some(37),
        };
        let mesh = surface.mesh(&model, 37);
        let Some(VertexAttributeValues::Float32x3(points)) =
            mesh.attribute(Mesh::ATTRIBUTE_POSITION)
        else {
            panic!("missing positions")
        };
        assert_eq!(
            points,
            &[
                [-0.5, 0., -0.5],
                [0.5, 0., -0.5],
                [0.5, 0.5, -0.5],
                [-0.5, 0.5, -0.5]
            ]
        );
        let Some(VertexAttributeValues::Float32x2(uv)) =
            mesh.attribute(Mesh::ATTRIBUTE_UV_0)
        else {
            panic!("missing surface addresses")
        };
        assert_eq!(uv, &[[24., 37.], [25., 37.], [26., 37.], [27., 37.]]);
    }

    /// Two mirrored sides must retain distinct UV frames, even when they sample the same layer.
    #[test]
    fn surface_table_preserves_mirrored_and_repeating_uvs() {
        let normal = BakedFace::builder()
            .corners([Vec3::ZERO, Vec3::X, Vec3::X + Vec3::Y, Vec3::Y])
            .normal(Vec3::Z)
            .uvs([
                Vec2::new(-1., 2.),
                Vec2::new(2., 2.),
                Vec2::new(2., 0.),
                Vec2::new(-1., 0.),
            ])
            .texture(voxel_block::TextureRef { base_layer: 7 })
            .build();
        let mut mirrored = normal.clone();
        mirrored.uvs.reverse();
        let mut table = SurfaceTable::default();
        let first = table.face(&normal, &Paint::default(), [3, 120]);
        let second = table.face(&mirrored, &Paint::default(), [3, 120]);
        assert_ne!(first, second);
        assert_eq!(table.face(&normal, &Paint::default(), [3, 120]), first);
        assert_eq!(table.words[first as usize], 7);
        assert_eq!(f32::from_bits(table.words[first as usize + 4]), -1.);
        assert_eq!(f32::from_bits(table.words[second as usize + 5]), 0.);
    }
}
