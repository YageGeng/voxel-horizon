//! Lighting options: light the voxel shaders add beyond Bevy's PBR.

use bevy::prelude::*;

/// Light effects of the voxel materials.
#[derive(Clone, Copy, Debug, PartialEq, Reflect)]
#[reflect(Default)]
pub struct LightingOptions {
    /// Whether bright texels of emissive textures, such as a torch's flame, glow.
    pub emission: bool,
}

impl Default for LightingOptions {
    /// The low preset's lighting, the cheapest fallback for keys a file leaves out.
    fn default() -> Self {
        super::ShaderProfile::Low.options().lighting
    }
}
