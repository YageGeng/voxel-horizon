//! Air fog over voxel surfaces.

use bevy::asset::RenderAssetUsages;
use bevy::prelude::*;
use bevy::render::storage::ShaderBuffer;
use typed_builder::TypedBuilder;

/// Fog parameters `voxel_fog.wesl` reads: a height haze and a border fog that fades terrain
/// into the sky behind it before the edge of the loaded world. Both take their color from
/// the view's atmosphere environment map, so views without one stay clear.
#[derive(Clone, Copy, Debug, PartialEq, Reflect, TypedBuilder)]
pub struct TerrainFog {
    /// Horizontal distance, in blocks, where terrain starts fading into the sky.
    #[builder(default = f32::MAX)]
    pub border_start: f32,
    /// Horizontal distance where terrain has fully faded; keep it inside the loaded terrain.
    /// The default leaves terrain unfaded at any distance.
    #[builder(default = f32::MAX)]
    pub border_end: f32,
    /// Haze extinction per block at and below [`Self::haze_floor`].
    #[builder(default = 0.0012)]
    pub haze_density: f32,
    /// Height below which haze is densest.
    #[builder(default = 63.)]
    pub haze_floor: f32,
    /// Rise, in blocks, over which haze thins by a factor of e.
    #[builder(default = 48.)]
    pub haze_height: f32,
}

impl Default for TerrainFog {
    /// Haze only, with no border fade.
    fn default() -> Self {
        Self::builder().build()
    }
}

impl From<TerrainFog> for Vec<f32> {
    /// The fields in the order `voxel_fog.wesl` declares them.
    fn from(fog: TerrainFog) -> Self {
        vec![
            fog.border_start,
            fog.border_end,
            fog.haze_density,
            fog.haze_floor,
            fog.haze_height,
        ]
    }
}

/// The one fog buffer every voxel and item material binds, so a new fog rewrites a few
/// bytes instead of every material's bind group.
#[derive(Clone, Debug, Resource)]
pub struct FogBuffer(pub Handle<ShaderBuffer>);

impl FogBuffer {
    /// A buffer holding the default fog: haze only.
    #[must_use]
    pub fn new(buffers: &mut Assets<ShaderBuffer>) -> Self {
        let mut buffer = ShaderBuffer::new(
            Vec::<f32>::from(TerrainFog::default()),
            RenderAssetUsages::all(),
        );
        buffer.label = "voxel fog".into();
        Self(buffers.add(buffer))
    }

    /// Makes every voxel and item material draw with `fog`.
    pub fn set(&self, buffers: &mut Assets<ShaderBuffer>, fog: TerrainFog) {
        if let Some(mut buffer) = buffers.get_mut(&self.0) {
            buffer.clear();
            buffer.extend(Vec::<f32>::from(fog));
        }
    }
}
