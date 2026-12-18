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

/// Where one action's fragments start and how fast they leave, relative to its direction.
/// The GPU program and the light bounds of its flight both read these numbers.
#[derive(Clone, Copy, Debug)]
pub(super) struct Launch {
    /// Distance of the starts along the direction, and their half-spread around that point.
    pub(super) start: (f32, f32),
    /// Speed ranges along the direction (outward from the middle for a break), then upward.
    pub(super) speed: [(f32, f32); 2],
    /// Peak extra speed along each sideways axis.
    pub(super) lateral: f32,
}

impl Scatter {
    /// Edge of one fragment in blocks.
    pub(super) const fn size(self) -> f32 {
        match self {
            Self::Chips => 0.012,
            _ => 1. / 16.,
        }
    }

    /// The launch of this action's fragments. A hit starts just off the struck face and
    /// scatters only across it; chips and a break scatter in every axis.
    pub(super) const fn launch(self) -> Launch {
        match self {
            Self::Hit => Launch {
                start: (0.01 + Self::Hit.size() / 2., 0.12),
                speed: [(0.6, 1.2), (0.8, 1.6)],
                lateral: 0.6,
            },
            Self::Chips => Launch {
                start: (0., 0.004),
                speed: [(0.15, 0.35), (0.1, 0.3)],
                lateral: 0.1,
            },
            Self::Break => Launch {
                start: (0., 0.),
                speed: [(2., 4.), (1.5, 3.)],
                lateral: 0.5,
            },
        }
    }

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
        // Written by the update pass with each light sample; nothing reads it at spawn.
        w.add_property("sunlight", Vec4::ZERO.into());
        // The render shader needs Bevy's wrapped time even in views without scene bindings.
        let block_time =
            w.prop(w.add_property("block_time", 0_f32.into())).expr();
        w.add_property("terrain_origin", IVec3::ZERO.into());
        w.add_property("terrain_page", 0u32.into());
        let range = |(a, b): (f32, f32)| w.lit(a).uniform(w.lit(b));
        let jitter = w.rand(VectorType::VEC3F) * w.lit(2.) - w.lit(Vec3::ONE);
        let size = self.size();
        let Launch {
            start: (offset, spread),
            speed: [along, up],
            lateral,
        } = self.launch();
        let (count, position, velocity) = match self {
            Self::Hit | Self::Chips => {
                let sideways = if matches!(self, Self::Hit) {
                    jitter * (w.lit(Vec3::ONE) - direction.clone().abs())
                } else {
                    jitter
                };
                let position = direction.clone() * w.lit(offset)
                    + sideways.clone() * w.lit(spread);
                let velocity = direction * range(along)
                    + sideways * w.lit(lateral)
                    + w.lit(Vec3::Y) * range(up);
                let count = if matches!(self, Self::Hit) { 2 } else { 3 };
                (count, position, velocity)
            },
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
                    * range(along)
                    + range((-lateral, lateral))
                        .vec3(range(up), range((-lateral, lateral)));
                (64, unit * extent, velocity)
            },
        };
        let (min, max) = self.lifetime();
        let attributes = [
            (Attribute::POSITION, position.expr()),
            (Attribute::VELOCITY, velocity.expr()),
            (Attribute::AGE, w.lit(0.).expr()),
            (Attribute::LIFETIME, range((min, max)).expr()),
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
        // Match the unfiltered classification and palette pair used for terrain.
        module.add_texture_slot("biome_map", SlotDimension::D2);
        module.add_texture_slot("biome_palette", SlotDimension::D2);
        // Append at slot 6 so existing terrain, shape, surface and biome slots keep their indices.
        module.add_texture_slot("block_extra", SlotDimension::D2Array);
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
        // Only the update pass knows the per-instance property index. Forward the clock
        // to the vertex modifier separately from Hanabi's bounded physics step.
        effect
            .update(TerrainMotion)
            .update(SetAttributeModifier::new(Attribute::F32_1, block_time))
            .render(SurfaceModifier)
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
