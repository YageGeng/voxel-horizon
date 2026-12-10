//! Light sources held in the player's hands, lighting the faces around them.

use bevy::asset::RenderAssetUsages;
use bevy::prelude::*;
use bevy::render::storage::ShaderBuffer;

/// The light one hand holds.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct HandLight {
    /// Block light level (0..=15) of the held source; 0 for anything that gives no light.
    pub level: f32,
    /// Linear RGB of the light.
    pub color: Vec3,
}

/// The light sources in the player's hands, which gameplay writes every frame, and the point
/// their light starts from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Resource)]
pub struct HeldLight {
    /// World position the light radiates from.
    pub origin: Vec3,
    /// The main hand's light.
    pub main: HandLight,
    /// The off hand's light.
    pub off: HandLight,
}

impl HeldLight {
    /// The buffer's three `vec4`s: origin and main level, main color and off level, off
    /// color.
    fn contents(&self) -> Vec<Vec4> {
        vec![
            self.origin.extend(self.main.level),
            self.main.color.extend(self.off.level),
            self.off.color.extend(0.),
        ]
    }
}

/// The [`HeldLight`] buffer every voxel material binds at 114.
#[derive(Clone, Debug, Resource)]
pub(crate) struct HeldLightBuffer(pub(crate) Handle<ShaderBuffer>);

impl HeldLightBuffer {
    /// A buffer holding no light, at its full size, so later writes keep bind groups valid.
    pub(crate) fn new(buffers: &mut Assets<ShaderBuffer>) -> Self {
        let mut buffer = ShaderBuffer::new(
            HeldLight::default().contents(),
            RenderAssetUsages::all(),
        );
        buffer.label = "voxel held light".into();
        Self(buffers.add(buffer))
    }

    /// Writes the current [`HeldLight`]; runs only when it changed or the buffer was made.
    pub(crate) fn follow(
        light: Res<'_, HeldLight>,
        buffer: Res<'_, Self>,
        mut buffers: ResMut<'_, Assets<ShaderBuffer>>,
    ) {
        if let Some(mut stored) = buffers.get_mut(&buffer.0) {
            stored.clear();
            for part in light.contents() {
                stored.extend(part.to_array());
            }
        }
    }
}
