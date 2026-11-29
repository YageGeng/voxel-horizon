//! The voxel material: StandardMaterial lighting with an array texture.

use bevy::pbr::{ExtendedMaterial, MaterialExtension};
use bevy::prelude::*;
use bevy::render::render_resource::AsBindGroup;
use bevy::render::storage::ShaderBuffer;
use bevy::shader::ShaderRef;
use voxel_assets::BlockTextures;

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
}

impl VoxelExt {
    /// Prepass and shadow shader: alpha-tests cutout texels.
    const PREPASS_SHADER: &str = "shaders/voxel_prepass.wesl";

    /// Forward fragment shader: picks the array layer and animation frame.
    const SHADER: &str = "shaders/voxel.wesl";
}

impl MaterialExtension for VoxelExt {
    fn fragment_shader() -> ShaderRef {
        VoxelExt::SHADER.into()
    }

    fn prepass_fragment_shader() -> ShaderRef {
        VoxelExt::PREPASS_SHADER.into()
    }
}

/// Block material: Bevy PBR lighting, fog and shadows, voxel textures.
pub type VoxelMaterial = ExtendedMaterial<StandardMaterial, VoxelExt>;

/// The two shared block materials.
#[derive(Clone, Debug, Resource)]
pub struct VoxelMaterials {
    /// Opaque and cutout faces (alpha-tested).
    pub solid: Handle<VoxelMaterial>,
    /// Water, glass and other blended faces.
    pub translucent: Handle<VoxelMaterial>,
}

impl VoxelMaterials {
    /// Creates [`VoxelMaterials`] once the texture array exists.
    pub(crate) fn create(
        mut commands: Commands<'_, '_>,
        textures: Res<'_, BlockTextures>,
        mut materials: ResMut<'_, Assets<VoxelMaterial>>,
    ) {
        let mut make = |alpha_mode| {
            materials.add(VoxelMaterial {
                base: StandardMaterial {
                    alpha_mode,
                    perceptual_roughness: 1.0,
                    reflectance: 0.1,
                    ..default()
                },
                extension: VoxelExt {
                    array: textures.array.clone(),
                    animations: textures.animations.clone(),
                },
            })
        };
        let solid = make(AlphaMode::Mask(0.5));
        let translucent = make(AlphaMode::Blend);
        commands.insert_resource(VoxelMaterials { solid, translucent });
    }
}
