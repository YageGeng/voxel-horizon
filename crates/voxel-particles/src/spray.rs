//! A bounded set of continuous Hanabi emitters at visible waterfall landings.

use bevy::prelude::*;
use bevy_hanabi::prelude::*;
use typed_builder::TypedBuilder;
use voxel_chunk::Chunk;
use voxel_core::GameState;
use voxel_mesh::WaterImpact;
use voxel_scene::{RenderAnchor, WaterImpacts};
use voxel_world::ChunkCoord;

use super::FragmentSun;

/// The receiving water cell, stable across mesh revisions and chunk seams.
#[derive(Component)]
pub(super) struct Spray(IVec3);

/// One nearby cell and the distance that determines its emission rate.
#[derive(Clone, Copy, Debug, PartialEq)]
struct NearbyImpact {
    site: WaterImpact,
    distance_squared: f32,
}

/// Properties updated together without resetting the motion of existing droplets.
#[derive(TypedBuilder)]
struct SprayParameters {
    transform: Transform,
    outward: Vec3,
    light: Vec3,
    rate: f32,
}

impl NearbyImpact {
    const SKYLIGHT: Vec3 = Vec3::new(1.24, 1.46, 1.68);
    const LAMPLIGHT: Vec3 = Vec3::new(1., 0.68, 0.38);
    const NEAR: f32 = 16.;
    const MID: f32 = 32.;
    const NEAR_RATE: f32 = 64.;
    const MID_RATE: f32 = 38.;
    const FAR_RATE: f32 = 12.;

    /// React to local light, changes of direction and camera motion without
    /// resetting any drops that the emitter has already launched.
    fn parameters(self, daylight: Vec3) -> SprayParameters {
        let Self {
            site,
            distance_squared,
        } = self;
        let transform = Transform::from_translation(
            site.cell.as_vec3() + Vec3::splat(0.5) + site.offset,
        );
        let outward = site.offset.with_y(0.).normalize_or_zero();
        // Attenuate spray with local light so dark caves do not grow luminous dots.
        let sky = f32::from(site.light.sky()) / 15.;
        let lamp = f32::from(site.light.lamp()) / 15.;
        let light = Self::SKYLIGHT * (sky * sky * daylight)
            + Self::LAMPLIGHT * (lamp * lamp);
        let rate = if distance_squared < Self::NEAR * Self::NEAR {
            Self::NEAR_RATE
        } else if distance_squared < Self::MID * Self::MID {
            Self::MID_RATE
        } else {
            Self::FAR_RATE
        };
        SprayParameters::builder()
            .transform(transform)
            .outward(outward)
            .light(light)
            .rate(rate)
            .build()
    }
}

/// One immutable GPU program for the entire world and a reusable list of nearby hits.
pub(super) struct SprayBudget {
    effect: Handle<EffectAsset>,
    texture: Handle<Image>,
    nearby: Vec<NearbyImpact>,
}

impl FromWorld for SprayBudget {
    /// Share the one small, soft-edged alpha mask across all spray instances.
    fn from_world(world: &mut World) -> Self {
        let texture = world
            .resource::<AssetServer>()
            .load("content/assets/horizon/textures/particle/water_spray.png");
        let effect = world
            .resource_mut::<Assets<EffectAsset>>()
            .add(Spray::effect());
        Self {
            effect,
            texture,
            nearby: Vec::with_capacity(Self::LIMIT),
        }
    }
}

impl Spray {
    /// Emit many small ballistic drops and a few larger, translucent wisps
    /// from a short line across the sheet. The GPU owns their entire flight.
    fn effect() -> EffectAsset {
        let w = ExprWriter::new();
        let outward = w.prop(w.add_property("outward", Vec3::Z.into()));
        let light = w.prop(w.add_property("light", Vec3::ONE.into()));
        let across = outward.clone().cross(w.lit(Vec3::Y));
        let range = |a: f32, b: f32| w.lit(a).uniform(w.lit(b));
        let start = across.clone() * range(-0.52, 0.52)
            + outward.clone() * range(0., 0.18)
            + w.lit(Vec3::Y * 0.03);
        let up = range(1.6, 4.1);
        let velocity = outward * range(0.2, 1.65)
            + across * range(-1.25, 1.25)
            + w.lit(Vec3::Y) * up.clone();
        // Return to the surface after 2v/g. Shorten the flight just enough
        // for the fade to finish before the particles could pass through rock.
        let lifetime = up * w.lit(2. / 12.) * range(0.84, 1.);
        let seed = w.rand(ScalarType::Float);
        let mist = seed.clone() * seed.clone() * seed.clone() * seed;
        // Small cores stay distinct while overlapping large, softer billows
        // form a low cloud of suspended water just above the foam.
        let size = range(0.055, 0.12) + mist.clone() * w.lit(0.42);
        let color = light.vec4_xyz_w(w.lit(0.86) - mist * w.lit(0.74));
        let initial = [
            (Attribute::POSITION, start.expr()),
            (Attribute::VELOCITY, velocity.expr()),
            (Attribute::LIFETIME, lifetime.expr()),
            (Attribute::AGE, w.lit(0.).expr()),
            (Attribute::SIZE, size.expr()),
            (Attribute::HDR_COLOR, color.expr()),
        ];
        let mut module = w.finish();
        module.add_texture_slot("spray", SlotDimension::D2);
        let gravity = AccelModifier::constant(&mut module, -Vec3::Y * 12.);
        let mut fade = bevy_hanabi::Gradient::new();
        for (age, opacity) in [(0., 0.3), (0.12, 1.), (0.58, 0.8), (1., 0.)] {
            fade.add_key(age, Vec3::ONE.extend(opacity));
        }
        // 64/s for at most 0.69 s, with spare slots for a frame of overlap.
        let mut effect = EffectAsset::new(
            48,
            SpawnerSettings::rate(NearbyImpact::NEAR_RATE.into()),
            module,
        )
        .with_name("Waterfall spray")
        .with_simulation_space(SimulationSpace::Global);
        for (attribute, value) in initial {
            effect = effect.init(SetAttributeModifier::new(attribute, value));
        }
        effect
            .update(gravity)
            .render(OrientModifier::default())
            .render(ParticleTextureModifier::new(0))
            .render(ColorOverLifetimeModifier {
                gradient: fade,
                blend: ColorBlendMode::Modulate,
                mask: ColorBlendMask::RGBA,
            })
    }
}

impl SprayBudget {
    /// Limit active GPU slots even beside a wide waterfall or in a player-made cascade.
    const LIMIT: usize = 20;
    const RANGE: f32 = 56.;

    /// Rank by receiving cell so duplicate revisions cannot occupy two slots.
    /// Use the coordinate as a stable tie-breaker while the eye is stationary.
    fn select<'a>(
        &mut self,
        eye: Option<Vec3>,
        regions: impl Iterator<Item = (&'a ChunkCoord, &'a WaterImpacts)>,
    ) {
        self.nearby.clear();
        let Some(eye) = eye else { return };
        let radius2 = Self::RANGE * Self::RANGE;
        for (chunk, impacts) in regions {
            // A distant chunk costs one box test, even in a dense cascade.
            let min = chunk.0.origin().as_vec3();
            let nearest = eye.clamp(min, min + Vec3::splat(Chunk::SIZE as f32));
            if eye.distance_squared(nearest) >= radius2 {
                continue;
            }
            for &site in &impacts.0 {
                let distance_squared = eye
                    .distance_squared(site.cell.as_vec3() + Vec3::splat(0.5));
                if distance_squared >= radius2 {
                    continue;
                }
                // Bound CPU storage and sorting work as well as GPU instance count.
                let slot = self.nearby.binary_search_by(|other| {
                    other
                        .distance_squared
                        .total_cmp(&distance_squared)
                        .then_with(|| {
                            other
                                .site
                                .cell
                                .to_array()
                                .cmp(&site.cell.to_array())
                        })
                });
                if let Err(index) = slot
                    && index < Self::LIMIT
                {
                    self.nearby.truncate(Self::LIMIT - 1);
                    self.nearby.insert(
                        index,
                        NearbyImpact {
                            site,
                            distance_squared,
                        },
                    );
                }
            }
        }
    }

    /// Keep matching native emitters alive across mesh and lighting revisions.
    /// A dry, unloaded or out-of-budget cell loses its emitter in this update.
    pub(super) fn update(
        mut commands: Commands<'_, '_>,
        anchor: RenderAnchor<'_, '_>,
        regions: Query<'_, '_, (&ChunkCoord, &WaterImpacts)>,
        sun: FragmentSun<'_, '_>,
        mut budget: Local<'_, Self>,
        mut active: Query<
            '_,
            '_,
            (
                Entity,
                &Spray,
                &mut Transform,
                &mut EffectSpawner,
                &mut EffectProperties,
            ),
        >,
    ) {
        budget.select(anchor.eye(), regions.iter());
        let Self {
            nearby,
            effect,
            texture,
        } = &mut *budget;
        let daylight = sun.spray_light();
        for (entity, spray, mut transform, mut spawner, properties) in
            &mut active
        {
            let Some(index) =
                nearby.iter().position(|hit| hit.site.cell == spray.0)
            else {
                commands.entity(entity).despawn();
                continue;
            };
            let SprayParameters {
                transform: next,
                outward,
                light,
                rate,
            } = nearby.swap_remove(index).parameters(daylight);
            transform.set_if_neq(next);
            if spawner.settings.count() != CpuValue::Single(rate) {
                spawner.settings.set_count(rate.into());
            }
            let properties = EffectProperties::set_if_changed(
                properties,
                "outward",
                outward.into(),
            );
            EffectProperties::set_if_changed(properties, "light", light.into());
        }
        for hit in nearby.drain(..) {
            let SprayParameters {
                transform,
                outward,
                light,
                rate,
            } = hit.parameters(daylight);
            let mut properties = EffectProperties::default();
            properties.set("outward", outward.into());
            properties.set("light", light.into());
            commands.spawn((
                Spray(hit.site.cell),
                ParticleEffect::new(effect.clone()),
                EffectMaterial {
                    images: vec![texture.clone()],
                },
                EffectSpawner::new(&SpawnerSettings::rate(rate.into())),
                properties,
                transform,
                DespawnOnExit(GameState::InGame),
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Duplicate cells and distant regions cost no extra native emitters, and
    /// a missing view or unloaded region must empty the previously used list.
    #[test]
    fn nearest_distinct_impacts_win_and_stale_candidates_retire() {
        let mut budget = SprayBudget {
            effect: Handle::default(),
            texture: Handle::default(),
            nearby: Vec::new(),
        };
        let site = |x| WaterImpact {
            cell: IVec3::new(x, 0, 0),
            offset: Vec3::X * 0.5,
            light: voxel_mesh::LightLevels::default(),
        };
        let origin = ChunkCoord(voxel_chunk::ChunkPos::default());
        let far_chunk = ChunkCoord(voxel_chunk::ChunkPos(IVec3::X * 2));
        let sites = WaterImpacts((0..32).rev().map(site).collect());
        let seam = WaterImpacts(vec![site(0), site(1)]);
        let far = WaterImpacts(vec![site(64)]);
        let eye = Vec3::splat(0.5);
        budget.select(
            Some(eye),
            [(&origin, &sites), (&origin, &seam), (&far_chunk, &far)]
                .into_iter(),
        );
        assert_eq!(budget.nearby.len(), SprayBudget::LIMIT);
        for (index, hit) in budget.nearby.iter().enumerate() {
            assert_eq!(hit.site.cell, IVec3::X * index as i32);
        }
        budget.select(
            Some(eye),
            [(&origin, &seam), (&far_chunk, &far)].into_iter(),
        );
        assert_eq!(budget.nearby.len(), 2);
        budget.select(
            Some(eye + Vec3::X * 64.),
            [(&origin, &seam), (&far_chunk, &far)].into_iter(),
        );
        assert_eq!(
            budget.nearby,
            vec![NearbyImpact {
                site: site(64),
                distance_squared: 0.
            }]
        );
        budget.select(None, [(&origin, &seam), (&far_chunk, &far)].into_iter());
        assert!(budget.nearby.is_empty());
    }
}
