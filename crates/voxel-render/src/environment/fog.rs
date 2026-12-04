//! Air fog over voxel surfaces.

use bevy::prelude::*;
use bevy::render::render_resource::ShaderType;
use typed_builder::TypedBuilder;

/// Fog parameters `voxel_fog.wesl` reads: a height haze and a border fog that fades terrain
/// into the sky behind it before the edge of the loaded world. Both take their color from
/// the view's atmosphere environment map, so views without one stay clear.
#[derive(Clone, Copy, Debug, PartialEq, Reflect, ShaderType, TypedBuilder)]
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
