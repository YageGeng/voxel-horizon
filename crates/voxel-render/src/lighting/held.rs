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
    /// Origin, hand levels and colors, followed by the selected local shadow source.
    fn contents(&self, projection: Vec4) -> [Vec4; 4] {
        [
            self.origin.extend(self.main.level),
            self.main.color.extend(self.off.level),
            self.off.color.extend(0.),
            projection,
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
            Vec::from(HeldLight::default().contents(Vec4::ZERO)),
            RenderAssetUsages::all(),
        );
        buffer.label = "voxel held light".into();
        Self(buffers.add(buffer))
    }

    /// Writes the current [`HeldLight`]; runs only when it changed or the buffer was made.
    pub(super) fn follow(
        light: Res<'_, HeldLight>,
        focus: Res<'_, ShadowFocus>,
        buffer: Res<'_, Self>,
        mut buffers: ResMut<'_, Assets<ShaderBuffer>>,
    ) {
        if let Some(mut stored) = buffers.get_mut(&buffer.0) {
            stored.clear();
            for part in light.contents(focus.0) {
                stored.extend(part.to_array());
            }
        }
    }
}

/// Positive w selects the hand light, negative w the nearest stationary light.
/// Magnitude fades shadows near the edge of the source selection radius.
#[derive(Resource, Default, PartialEq)]
pub(super) struct ShadowFocus(Vec4);

#[derive(Component)]
pub(super) struct LocalCaster;

/// Only active scene cameras can choose a stationary light. The world-space
/// pose follows a moving parent even before light transforms propagate.
type Eyes<'w, 's> = Query<
    'w,
    's,
    (&'static Camera, &'static crate::CameraPose),
    With<crate::CameraEnvironment>,
>;

#[derive(bevy::ecs::system::SystemParam, typed_builder::TypedBuilder)]
pub(super) struct Sources<'w, 's> {
    hands: Res<'w, HeldLight>,
    #[builder(default)]
    options: Option<Res<'w, crate::ShaderOptions>>,
    #[builder(default)]
    volume: Option<Res<'w, super::ColoredLightVolume>>,
    cameras: Eyes<'w, 's>,
}

impl ShadowFocus {
    /// Keep one point cubemap active around the eye. The regular flood still
    /// transports diffuse light. The map modulates its direct component and
    /// the small physical light gives specular highlights on actors and water.
    pub(super) fn project(
        mut commands: Commands<'_, '_>,
        mut focus: ResMut<'_, Self>,
        sources: Sources<'_, '_>,
        mut lights: Query<
            '_,
            '_,
            (Entity, &mut Transform, &mut PointLight),
            With<LocalCaster>,
        >,
        mut map: Option<ResMut<'_, bevy::light::PointLightShadowMap>>,
    ) {
        let Sources {
            hands,
            options,
            volume,
            cameras,
        } = sources;
        let source = options
            .as_deref()
            .filter(|opt| !opt.classic && opt.lighting.local_shadows)
            .and_then(|opt| {
                if opt.lighting.held_light
                    && hands.main.level.max(hands.off.level) > 0.
                {
                    let color = (hands.main.color * hands.main.level
                        + hands.off.color * hands.off.level)
                        / 15.;
                    return Some((hands.origin.extend(1.), color));
                }
                let eye =
                    cameras.iter().find(|(c, _)| c.is_active)?.1.translation;
                let last = (focus.0.w < 0.).then_some(focus.0.truncate());
                let (point, tint) = volume.as_deref()?.nearest(eye, last)?;
                let reach = ((18. - eye.distance(point)) / 4.).clamp(0., 1.);
                Some((point.extend(-reach), tint))
            });
        let Some((origin, energy)) = source else {
            focus.set_if_neq(Self::default());
            for (entity, _, _) in &lights {
                commands.entity(entity).despawn();
                tracing::debug!("released local shadow cubemap");
            }
            return;
        };
        if let Some(map) = map.as_mut() {
            let size = if options.as_deref().is_some_and(|settings| {
                settings.lighting.colored_light == crate::ColoredLight::Far
            }) {
                1024
            } else {
                512
            };
            if map.size != size {
                map.size = size;
            }
        }
        focus.set_if_neq(Self(origin));
        let position = origin.truncate();
        let color = Color::linear_rgb(energy.x, energy.y, energy.z);
        let intensity = 16_000. * origin.w.abs();
        let mut casters = lights.iter_mut();
        if let Some((_, mut transform, mut light)) = casters.next() {
            transform.set_if_neq(Transform::from_translation(position));
            if light.color != color {
                light.color = color;
            }
            if light.intensity.to_bits() != intensity.to_bits() {
                light.intensity = intensity;
            }
            // Preserve the first cubemap if a scene transition left extra casters.
            for (entity, _, _) in casters {
                tracing::warn!(
                    "removing duplicate local shadow caster {entity}"
                );
                commands.entity(entity).despawn();
            }
        } else {
            commands.spawn((
                LocalCaster,
                Transform::from_translation(position),
                PointLight {
                    color,
                    intensity,
                    range: 16.,
                    radius: 0.12,
                    shadow_maps_enabled: true,
                    // The inner half-block is the emitter or the player's body;
                    // clipping it prevents an opaque lamp shadowing itself.
                    shadow_map_near_z: 0.54,
                    shadow_depth_bias: 0.035,
                    ..default()
                },
                DespawnOnExit(voxel_core::GameState::InGame),
            ));
            tracing::debug!("created local shadow cubemap at {position:?}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Recover from duplicate scene lights without spawning a new map each frame.
    #[test]
    fn projection_recovers_one_caster_and_releases_it_in_the_dark() {
        let mut app = App::new();
        let mut options = crate::ShaderOptions::default();
        options.lighting.held_light = true;
        options.lighting.local_shadows = true;
        let hands = HeldLight {
            origin: Vec3::new(4., 5., 6.),
            main: HandLight {
                level: 13.,
                ..default()
            },
            ..default()
        };
        app.insert_resource(options)
            .insert_resource(hands)
            .init_resource::<ShadowFocus>()
            .add_systems(Update, ShadowFocus::project);
        for _ in 0..2 {
            app.world_mut().spawn((LocalCaster, PointLight::default()));
        }
        app.update();
        app.update();
        let mut casters = app
            .world_mut()
            .query_filtered::<&Transform, With<LocalCaster>>();
        assert_eq!(
            casters.single(app.world()).unwrap().translation,
            hands.origin
        );
        app.world_mut().resource_mut::<HeldLight>().main.level = 0.;
        app.update();
        assert_eq!(casters.iter(app.world()).count(), 0);
    }
}
