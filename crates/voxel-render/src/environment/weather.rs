//! One camera-local atmosphere sample drives all visible effects in the same frame.
use crate::{CameraEnvironment, DayTimeVisuals, SkyFrame, SkyLight};
use bevy::{
    camera::visibility::NoFrustumCulling,
    light::NotShadowCaster,
    prelude::*,
    render::{
        extract_resource::ExtractResource, render_resource::AsBindGroup,
        storage::ShaderBuffer,
    },
    shader::ShaderRef,
};
use typed_builder::TypedBuilder;
use voxel_core::{Lightning, Weather};

/// The simulation owns the field. This view additionally knows the eye's shelter,
/// the precipitation phase and the strongest visible lightning stroke.
#[derive(
    Resource,
    ExtractResource,
    Clone,
    Copy,
    Default,
    Debug,
    PartialEq,
    TypedBuilder,
)]
#[extract_app(bevy::render::RenderApp)]
pub struct WeatherFrame {
    pub air: Weather,
    pub drift: Vec2,
    pub snowy: bool,
    pub exposed: bool,
    pub flash: f32,
    #[builder(default)]
    pub bolt: Option<Lightning>,
}

impl WeatherFrame {
    // Only the visual noise wraps. Weather cells keep their absolute coordinates.
    const CLOUD_PERIOD: f64 = 16_384.;

    /// Derive the same translation for all viewers at a given world time.
    /// Wind adds a local offset without accumulating a per-client history.
    pub fn cloud_drift(air: Weather, ticks: f64) -> Vec2 {
        if air.cloud <= 0. {
            return Vec2::ZERO;
        }
        let travel = voxel_core::solar_seconds(ticks) * Weather::ADVECTION;
        Vec2::splat(travel.rem_euclid(Self::CLOUD_PERIOD) as f32)
            - air.wind * 0.65
    }

    /// Cloud extinction removes the direct beam first. Retain diffuse skylight
    /// so the darkest thunderstorm still reveals the terrain silhouette.
    pub fn transmission(self) -> f32 {
        (1. - 0.74 * self.air.cloud.powi(2)) * (1. - 0.64 * self.air.rain)
    }
}

/// The same packed field is bound to the sky and all terrain passes. Keeping
/// the handle stable avoids rebuilding the material on every forecast update.
#[derive(Asset, AsBindGroup, TypePath, Debug, Clone)]
pub(crate) struct CloudLayer {
    #[storage(111, read_only)]
    sky: Handle<ShaderBuffer>,
}

impl Material for CloudLayer {
    /// The entry point integrates the weather layer along each visible sky ray.
    fn fragment_shader() -> ShaderRef {
        "shaders/clouds.wesl".into()
    }

    /// Blend over the atmospheric sky, with opaque terrain occluding the layer.
    fn alpha_mode(&self) -> AlphaMode {
        AlphaMode::Blend
    }

    /// Draw behind water, rain and glass even when the mesh is camera-centered.
    fn depth_bias(&self) -> f32 {
        -2800.
    }

    /// Clouds never overwrite the terrain depth used by water and contact shadows.
    fn enable_prepass() -> bool {
        false
    }

    /// The projected weather field provides the cloud shadow, not the enclosing box.
    fn enable_shadows() -> bool {
        false
    }
}

impl CloudLayer {
    /// Camera-centered inward faces need no per-frame geometry or sky texture.
    pub(crate) fn spawn(
        mut commands: Commands<'_, '_>,
        mut meshes: ResMut<'_, Assets<Mesh>>,
        mut clouds: ResMut<'_, Assets<Self>>,
        sky: Res<'_, SkyLight>,
    ) {
        let inside = Mesh::from(Cuboid::from_size(Vec3::splat(4608.)))
            .with_inverted_winding()
            .expect("triangulated sky box");
        commands.spawn((
            Mesh3d(meshes.add(inside)),
            MeshMaterial3d(clouds.add(Self { sky: sky.0.clone() })),
            NoFrustumCulling,
            NotShadowCaster,
            Visibility::Hidden,
            DespawnOnExit(voxel_core::GameState::InGame),
        ));
    }

    /// Clear nights still show airglow. A submerged camera skips the sky pass.
    pub(crate) fn follow(
        weather: Res<'_, WeatherFrame>,
        sky: Res<'_, SkyFrame>,
        cameras: Query<
            '_,
            '_,
            (&Camera, &super::CameraPose, &CameraEnvironment),
            Without<MeshMaterial3d<Self>>,
        >,
        mut clouds: Query<
            '_,
            '_,
            (&mut Transform, &mut Visibility),
            With<MeshMaterial3d<Self>>,
        >,
    ) {
        let camera = cameras.iter().find(|(c, _, _)| c.is_active);
        for (mut transform, mut visible) in &mut clouds {
            if let Some((_, eye, env)) = camera
                && !env.underwater
                && (weather.air.cloud > 0.001
                    || weather.flash > 0.
                    || sky.night() > 0.)
            {
                transform.translation = eye.translation;
                visible.set_if_neq(Visibility::Inherited);
            } else {
                visible.set_if_neq(Visibility::Hidden);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The CPU wrap length and the shader's tile must agree at every seam.
    #[test]
    fn cloud_period_matches_the_shader() {
        use wgsl_parse::syntax::{
            DeclarationKind, Expression, GlobalDeclaration, LiteralExpression,
        };

        // Read the named declaration, independent of layout, annotations
        // and comments. A reference to the name is not a declaration.
        let module = wgsl_parse::parse_str(include_str!("../weather_sky.wesl"))
            .expect("parse the shared cloud field");
        let period = module
            .global_declarations
            .iter()
            .find_map(|node| {
                let GlobalDeclaration::Declaration(decl) = node.node() else {
                    return None;
                };
                if decl.kind != DeclarationKind::Const
                    || *decl.ident.name() != "CLOUD_PERIOD"
                {
                    return None;
                }
                match decl.initializer.as_deref()? {
                    Expression::Literal(LiteralExpression::AbstractFloat(
                        v,
                    )) => Some(*v),
                    Expression::Literal(LiteralExpression::F32(v)) => {
                        Some(f64::from(*v))
                    },
                    Expression::Literal(LiteralExpression::AbstractInt(v)) => {
                        Some(*v as f64)
                    },
                    _ => None,
                }
            })
            .expect("CLOUD_PERIOD must be a numeric constant");
        assert_eq!(period.to_bits(), WeatherFrame::CLOUD_PERIOD.to_bits());
        let air = Weather {
            cloud: 1.,
            rain: 0.,
            wind: Vec2::new(-2., 4.),
        };
        let per_tick = voxel_core::solar_seconds(1.) * Weather::ADVECTION;
        let cycle = period / per_tick;
        let offset = WeatherFrame::cloud_drift(air, 0.25);
        assert!(
            offset.abs_diff_eq(
                WeatherFrame::cloud_drift(air, cycle + 0.25),
                1e-5
            )
        );
        assert!(offset.abs_diff_eq(Vec2::splat(0.04) - air.wind * 0.65, 1e-5));
        assert_eq!(
            WeatherFrame::cloud_drift(Weather::default(), cycle),
            Vec2::ZERO
        );
    }
}
