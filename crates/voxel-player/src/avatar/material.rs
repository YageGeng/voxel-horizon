//! The world rig shares one skin material. Its screen-space cutout belongs only to the player lens.
use bevy::{
    mesh::MeshTag,
    pbr::{ExtendedMaterial, MaterialExtension},
    prelude::*,
    render::render_resource::AsBindGroup,
    shader::ShaderRef,
};

use super::pose::Joint;
use crate::camera::AimProjection;

pub(super) type BodyMaterial = ExtendedMaterial<StandardMaterial, AimCutout>;

/// The opaque skin reads the sight window from each world part's existing GPU instance data.
#[derive(Asset, AsBindGroup, Clone, Reflect)]
pub(super) struct AimCutout {}

impl AimCutout {
    /// Encodes viewport UV for WESL's unpack2x16unorm, reserving zero for a complete skin.
    pub(super) fn tag(aim: AimProjection) -> u32 {
        let ndc = match aim {
            AimProjection::Visible(p) if p.abs().max_element() <= 1. => p,
            _ => return 0,
        };
        let uv = Vec2::splat(0.5) + ndc * Vec2::new(0.5, -0.5);
        let bits = (uv * f32::from(u16::MAX)).round().as_uvec2();
        (bits.x | (bits.y << 16)).max(1)
    }

    /// Keeps the shared material and its bind group stable while the reticle moves.
    pub(super) fn update(
        aim: Res<'_, AimProjection>,
        mut parts: Query<'_, '_, &mut MeshTag, With<Joint>>,
    ) {
        let tag = Self::tag(*aim);
        for mut part in &mut parts {
            part.set_if_neq(MeshTag::new(tag));
        }
    }
}

impl MaterialExtension for AimCutout {
    /// Shades the opaque skin normally outside the reticle.
    fn fragment_shader() -> ShaderRef {
        "shaders/avatar.wesl".into()
    }

    /// Only the forward pass knows the cutout. Let it write the surviving depth samples.
    /// The independent shadow pass still uses the complete opaque rig.
    fn enable_prepass() -> bool {
        false
    }
}
