//! The three emission patterns share one fragment material and terrain integrator.
use bevy::prelude::{IVec3, Vec3, Vec4};
use bevy_hanabi::prelude::*;
use voxel_block::Layer;

use super::{surface::SurfaceModifier, terrain::TerrainMotion};

/// Each pattern reserves exactly the number of GPU slots used by one action.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(super) enum Scatter {
    Hit,
    Break,
    Chips,
}

impl Scatter {
    /// Lifetime bounds also determine when the one-shot emitter can be reclaimed.
    pub(super) const fn lifetime(self) -> (f32, f32) {
        match self {
            Self::Hit => (0.35, 0.7),
            Self::Break => (0.5, 1.2),
            Self::Chips => (0.3, 0.5),
        }
    }

    /// Builds a reusable GPU program; all event-specific values are instance properties.
    pub(super) fn effect(self, layer: Layer, bank: usize) -> EffectAsset {
        let w = ExprWriter::new();
        let direction = w.prop(w.add_property("direction", Vec3::ZERO.into()));
        let extent = w.prop(w.add_property("extent", Vec3::ONE.into()));
        let sun = w.prop(w.add_property("sunlight", Vec4::ZERO.into()));
        w.add_property("terrain_origin", IVec3::ZERO.into());
        w.add_property("terrain_page", 0u32.into());
        let range = |a: f32, b: f32| w.lit(a).uniform(w.lit(b));
        let jitter = w.rand(VectorType::VEC3F) * w.lit(2.) - w.lit(Vec3::ONE);
        let size = match self {
            Self::Chips => 0.012,
            _ => 1. / 16.,
        };
        let (count, position, velocity) = match self {
            Self::Hit => {
                let lateral =
                    jitter * (w.lit(Vec3::ONE) - direction.clone().abs());
                let position = direction.clone() * w.lit(0.01 + size * 0.5)
                    + lateral.clone() * w.lit(0.12);
                let velocity = direction * range(0.6, 1.2)
                    + lateral * w.lit(0.6)
                    + w.lit(Vec3::Y) * range(0.8, 1.6);
                (2, position, velocity)
            }
            Self::Chips => (
                3,
                jitter.clone() * w.lit(0.004),
                direction * range(0.15, 0.35)
                    + jitter * w.lit(0.1)
                    + w.lit(Vec3::Y) * range(0.1, 0.3),
            ),
            Self::Break => {
                // Every cell in the 4x4x4 lattice gets exactly one fragment.
                let i = w.attr(Attribute::PARTICLE_COUNTER);
                let x = (i.clone() % w.lit(4u32)).cast(ScalarType::Float);
                let y = (i.clone() / w.lit(4u32) % w.lit(4u32))
                    .cast(ScalarType::Float);
                let z =
                    (i / w.lit(16u32) % w.lit(4u32)).cast(ScalarType::Float);
                let unit =
                    (x.vec3(y, z) + w.lit(Vec3::splat(0.5))) * w.lit(0.25);
                let velocity = (unit.clone() - w.lit(Vec3::splat(0.5)))
                    * range(2., 4.)
                    + range(-0.5, 0.5).vec3(range(1.5, 3.), range(-0.5, 0.5));
                (64, unit * extent, velocity)
            }
        };
        let (min, max) = self.lifetime();
        let attributes = [
            (Attribute::POSITION, position.expr()),
            (Attribute::VELOCITY, velocity.expr()),
            (Attribute::AGE, w.lit(0.).expr()),
            (Attribute::LIFETIME, range(min, max).expr()),
            (Attribute::F32_0, w.lit(size).expr()),
            // Wait for a valid cell light sample before drawing.
            (Attribute::SIZE, w.lit(0.).expr()),
            (Attribute::U32_0, w.lit(0u32).expr()),
            (
                Attribute::U32_1,
                (w.rand(ScalarType::Float) * w.lit(16_777_216.0))
                    .cast(ScalarType::Uint)
                    .expr(),
            ),
            (Attribute::F32X4_0, sun.expr()),
        ];
        let alpha = match layer {
            Layer::Opaque => AlphaMode::Opaque,
            Layer::Cutout => AlphaMode::Mask(w.lit(0.5).expr()),
            Layer::Translucent => AlphaMode::Blend,
        };
        let mut module = w.finish();
        // Hanabi caches compute texture bindings by layout; each atlas bank has a distinct layout.
        module.add_texture_slot(
            format!("terrain_{bank}"),
            SlotDimension::D2Array,
        );
        module.add_texture_slot("shapes", SlotDimension::D2);
        module.add_texture_slot("block_array", SlotDimension::D2Array);
        module.add_texture_slot("pack_surface", SlotDimension::D2);
        module.add_texture_slot("biome_map", SlotDimension::D2Array);
        let mut effect = EffectAsset::new(
            count,
            SpawnerSettings::once((count as f32).into())
                .with_starts_active(false),
            module,
        )
        .with_name(format!("Voxel fragments {self:?} {layer:?}"))
        .with_alpha_mode(alpha)
        .with_simulation_space(SimulationSpace::Global)
        .with_motion_integration(MotionIntegration::None)
        .with_simulation_condition(SimulationCondition::Always);
        for (attribute, value) in attributes {
            effect = effect.init(SetAttributeModifier::new(attribute, value));
        }
        effect.update(TerrainMotion).render(SurfaceModifier)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each action fires its complete burst once and reserves exactly that many GPU particles.
    #[test]
    fn actions_allocate_their_authored_burst_counts() {
        for (kind, count) in
            [(Scatter::Hit, 2), (Scatter::Break, 64), (Scatter::Chips, 3)]
        {
            let asset = kind.effect(Layer::Opaque, 0);
            assert_eq!(asset.capacity(), count);
            assert!(asset.spawner.is_once());
            assert_eq!(asset.spawner.count(), CpuValue::Single(count as f32));
        }
    }
}
