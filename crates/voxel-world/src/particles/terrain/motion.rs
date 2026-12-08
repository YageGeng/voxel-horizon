//! Integrates the particle body and samples its light in Hanabi's update pass.
use std::borrow::Cow;

use bevy::prelude::Reflect;
use bevy_hanabi::prelude::*;

/// GPU motion modifier shared by mining and knapping fragments.
#[derive(Debug, Clone, Copy, Reflect)]
pub(in crate::particles) struct TerrainMotion;

impl Modifier for TerrainMotion {
    /// Collision, drag and lighting run once per live particle in the update compute pass.
    fn context(&self) -> ModifierContext {
        ModifierContext::Update
    }

    /// Explicit dependencies keep custom values in the generated particle buffer layout.
    fn attributes(&self) -> Cow<'_, [Attribute]> {
        Cow::Borrowed(&[
            Attribute::POSITION,
            Attribute::VELOCITY,
            Attribute::AGE,
            Attribute::LIFETIME,
            Attribute::SIZE,
            Attribute::F32_0,
            Attribute::U32_0,
            Attribute::F32X4_0,
        ])
    }

    /// Copies this immutable modifier when effect assets are specialized.
    fn boxed_clone(&self) -> BoxedModifier {
        Box::new(*self)
    }

    /// Includes the authored WESL body into Hanabi's generated Bevy shader asset.
    fn apply(
        &self,
        _: &mut Module,
        context: &mut ShaderWriter<'_>,
    ) -> Result<(), ExprError> {
        context.extra_code.push_str(include_str!(
            "../../../../../assets/shaders/particle_terrain.wesl"
        ));
        context.main_code.push_str("\nupdate_debris_terrain(&particle);\nis_alive = particle.age < particle.lifetime;\n");
        Ok(())
    }
}
