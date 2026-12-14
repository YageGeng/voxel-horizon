//! A rotating stellar field and a phased moon, drawn behind weather and terrain.
//! The low-cost sky also draws a solar disk in place of atmospheric scattering.

use std::f32::consts::{FRAC_1_SQRT_2, TAU};

use bevy::asset::RenderAssetUsages;
use bevy::camera::visibility::NoFrustumCulling;
use bevy::image::{ImageLoaderSettings, ImageSampler};
use bevy::light::NotShadowCaster;
use bevy::math::Affine2;
use bevy::mesh::{Indices, PrimitiveTopology};
use bevy::prelude::*;
use voxel_core::GameState;

use super::{CameraEnvironment, DayTimeVisuals, SkyFrame};
use crate::ShaderOptions;

/// The dome of stars, the moon and the classic sun, with the materials whose color and phase
/// it updates and the parts it shows and hides.
#[derive(Component, typed_builder::TypedBuilder)]
pub(crate) struct SkyDome {
    /// Vertex magnitude and temperature are modulated by twilight.
    stars: Handle<StandardMaterial>,
    /// The moon's material, showing one cell of the phases texture.
    moon: Handle<StandardMaterial>,
    /// The stars and the moon, out while the stars are.
    night: [Entity; 2],
    /// The classic sun, shown only while shaders are off and the sun is up.
    sun: Entity,
    /// Keep the last visible state on this dome so a new world always refreshes it.
    #[builder(default)]
    appearance: Option<DomeAppearance>,
}

/// Only changes to these values need material or visibility work.
#[derive(Clone, Copy, PartialEq, typed_builder::TypedBuilder)]
pub(crate) struct DomeAppearance {
    classic: bool,
    show_sun: bool,
    show_moon: bool,
    brightness: f32,
    phase: u64,
}

impl SkyDome {
    /// Keep the moon and stellar field beyond the streamed world and weather layer.
    const RADIUS: f32 = 4096.;
    /// Turn local phase texture coordinates into the sky's equatorial frame.
    const FRAME: Quat = Quat::from_xyzw(0., -FRAC_1_SQRT_2, 0., FRAC_1_SQRT_2);
    const STAR_GAIN: f32 = 1.26;
    const MOON_GAIN: f32 = 1.65;
    const CLASSIC_GAIN: f32 = 1.;
    const SUN_HALF: f32 = 0.076 * Self::RADIUS;
    const STARS: usize = 3600;

    /// Uniform equal-area sampling outside an inclined, denser stellar belt.
    /// Most stars are dim pinpoints. A few orange or ice-blue giants survive
    /// the brightest twilight and give the sky a recognizable orientation.
    fn stars() -> Mesh {
        let mut random = fastrand::Rng::with_seed(0xdaa7_1802);
        let mut positions = Vec::with_capacity(Self::STARS * 4);
        let mut normals = Vec::with_capacity(Self::STARS * 4);
        let mut colors = Vec::with_capacity(Self::STARS * 4);
        let tilt = Quat::from_rotation_x(0.91) * Quat::from_rotation_z(-0.37);
        for index in 0..Self::STARS {
            let longitude = random.f32() * TAU;
            let y = if index < Self::STARS / 3 {
                let latitude =
                    (random.f32() + random.f32() + random.f32() - 1.5) * 0.19;
                latitude + (longitude * 3.).sin() * 0.028
            } else {
                random.f32() * 2. - 1.
            };
            let radius = (1. - y * y).sqrt();
            let radial = tilt
                * Vec3::new(
                    longitude.cos() * radius,
                    y,
                    longitude.sin() * radius,
                );
            let center = radial * Self::RADIUS;
            let facing = -radial;
            let side = facing.any_orthonormal_vector();
            let up = facing.cross(side);
            let size = random.f32().powi(4);
            let half = (0.00085 + size * 0.00156) * Self::RADIUS;
            let warmth = random.f32();
            let hue = Vec3::new(0.46, 0.71, 1.)
                .lerp(Vec3::new(1., 0.81, 0.61), warmth);
            let tint = (hue * (0.29 + size * 1.3)).extend(1.).to_array();
            for (x, y) in [(1., -1.), (1., 1.), (-1., 1.), (-1., -1.)] {
                positions.push(center + (side * x + up * y) * half);
                normals.push(facing);
                colors.push(tint);
            }
        }
        Self::quads(positions, normals, None)
            .with_inserted_attribute(Mesh::ATTRIBUTE_COLOR, colors)
    }

    /// The disk covers about five degrees, large enough to read the phase at low resolution.
    fn moon() -> Mesh {
        let half = 0.063 * Self::RADIUS;
        let corners = [
            (Vec3::new(-half, -Self::RADIUS, half), [1., 1.]),
            (Vec3::new(half, -Self::RADIUS, half), [0., 1.]),
            (Vec3::new(half, -Self::RADIUS, -half), [0., 0.]),
            (Vec3::new(-half, -Self::RADIUS, -half), [1., 0.]),
        ];
        Self::quads(
            corners.map(|(corner, _)| Self::FRAME * corner).to_vec(),
            vec![Self::FRAME * Vec3::Y; 4],
            Some(corners.map(|(_, uv)| uv).to_vec()),
        )
    }

    /// The classic sun: a square of half-width [`Self::SUN_HALF`] at the sky frame's +Y,
    /// toward which [`SkyFrame::sky_rotation`] turns the real sun, facing the dome's center.
    fn sun() -> Mesh {
        let half = Self::SUN_HALF;
        let corners = [
            (Vec3::new(-half, Self::RADIUS, -half), [0., 0.]),
            (Vec3::new(half, Self::RADIUS, -half), [1., 0.]),
            (Vec3::new(half, Self::RADIUS, half), [1., 1.]),
            (Vec3::new(-half, Self::RADIUS, half), [0., 1.]),
        ];
        Self::quads(
            corners.map(|(corner, _)| Self::FRAME * corner).to_vec(),
            vec![Self::FRAME * Vec3::NEG_Y; 4],
            Some(corners.map(|(_, uv)| uv).to_vec()),
        )
    }

    /// A mesh of quads from four corners each, in order around the quad.
    fn quads(
        positions: Vec<Vec3>,
        normals: Vec<Vec3>,
        uvs: Option<Vec<[f32; 2]>>,
    ) -> Mesh {
        let count = u32::try_from(positions.len() / 4).unwrap_or(0);
        let indices = (0..count)
            .flat_map(|quad| [0, 1, 2, 0, 2, 3].map(|corner| quad * 4 + corner))
            .collect();
        let mesh = Mesh::new(
            PrimitiveTopology::TriangleList,
            RenderAssetUsages::RENDER_WORLD,
        )
        .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, positions)
        .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, normals)
        .with_inserted_indices(Indices::U32(indices));
        match uvs {
            Some(uvs) => {
                mesh.with_inserted_attribute(Mesh::ATTRIBUTE_UV_0, uvs)
            },
            None => mesh,
        }
    }

    /// Spawns the dome for the world being entered.
    pub(crate) fn spawn(
        mut commands: Commands<'_, '_>,
        assets: Res<'_, AssetServer>,
        mut meshes: ResMut<'_, Assets<Mesh>>,
        mut materials: ResMut<'_, Assets<StandardMaterial>>,
        mut images: ResMut<'_, Assets<Image>>,
    ) {
        // Unlit, added over the sky and seen from inside the dome.
        let glow = |base_color: Color, texture: Option<Handle<Image>>| {
            StandardMaterial {
                base_color,
                base_color_texture: texture,
                unlit: true,
                alpha_mode: AlphaMode::Add,
                double_sided: true,
                cull_mode: None,
                fog_enabled: false,
                ..default()
            }
        };
        // A fresh load takes the nearest sampler. On the first world the content pack's
        // load, with the default linear sampler, is still in memory and the settings are
        // ignored, so its sampler is set here instead.
        let mut texture = |path: &'static str| {
            let image = assets
                .load_builder()
                .with_settings(|settings: &mut ImageLoaderSettings| {
                    settings.sampler = ImageSampler::nearest();
                })
                .load(path);
            if let Some(mut loaded) = images.get_mut(&image) {
                loaded.sampler = ImageSampler::nearest();
            }
            image
        };
        let phases = texture(
            "content/assets/horizon/textures/environment/moon_phases.png",
        );
        let sun_texture =
            texture("content/assets/horizon/textures/environment/sun.png");
        let stars = materials.add(glow(Color::BLACK, None));
        let moon = materials.add(glow(
            Color::linear_rgb(
                Self::MOON_GAIN,
                Self::MOON_GAIN,
                Self::MOON_GAIN,
            ),
            Some(phases),
        ));
        let sun = materials.add(glow(
            Color::linear_rgb(
                Self::CLASSIC_GAIN,
                Self::CLASSIC_GAIN,
                Self::CLASSIC_GAIN,
            ),
            Some(sun_texture),
        ));
        // Hidden until the dome first follows the clock and the options.
        let mut part = |mesh: Mesh, material: &Handle<StandardMaterial>| {
            commands
                .spawn((
                    Mesh3d(meshes.add(mesh)),
                    MeshMaterial3d(Handle::clone(material)),
                    NotShadowCaster,
                    // The dome lies beyond the cameras' far plane, which culling would honor.
                    NoFrustumCulling,
                    Visibility::Hidden,
                ))
                .id()
        };
        let night = [part(Self::stars(), &stars), part(Self::moon(), &moon)];
        let sun_part = part(Self::sun(), &sun);
        commands
            .spawn((
                Self::builder()
                    .stars(stars)
                    .moon(moon)
                    .night(night)
                    .sun(sun_part)
                    .build(),
                Transform::default(),
                Visibility::default(),
                DespawnOnExit(GameState::InGame),
            ))
            .add_children(&[night[0], night[1], sun_part]);
        tracing::info!(
            "sky dome spawned with stars, the moon and the classic sun"
        );
    }

    /// Center and rotate the dome every frame. Refresh visibility, brightness and
    /// moon phase only when their displayed values or the dome change.
    pub(crate) fn follow(
        sky: Res<'_, SkyFrame>,
        options: Option<Res<'_, ShaderOptions>>,
        cameras: Query<
            '_,
            '_,
            (&Camera, &super::CameraPose),
            With<CameraEnvironment>,
        >,
        dome: Single<'_, '_, (&mut Self, &mut Transform)>,
        mut parts: Query<
            '_,
            '_,
            (&mut Visibility, &mut Transform),
            Without<SkyDome>,
        >,
        mut materials: ResMut<'_, Assets<StandardMaterial>>,
    ) {
        let (mut dome, mut transform) = dome.into_inner();
        if let Some((_, camera)) =
            cameras.iter().find(|(camera, _)| camera.is_active)
        {
            transform.translation = camera.translation;
        }
        // Horizon crossings are frame-sensitive even when the server clock is unchanged.
        transform.rotation = sky.sky_rotation();
        let classic = options.is_some_and(|options| options.classic);
        let show_sun = classic && (transform.rotation * Vec3::Y).y > 0.;
        let moon = sky.moon_rotation();
        // The moon mesh faces the anti-solar point in dome coordinates.
        // Apply only the relative lunar orbit to avoid rotating it twice.
        if let Ok((_, mut local)) = parts.get_mut(dome.night[1]) {
            local.rotation = transform.rotation.inverse() * moon;
        }
        let show_moon = (moon * Vec3::NEG_Y).y > -0.12;
        let phase = sky.moon_phase();
        let brightness = sky.star_brightness();
        let appearance = DomeAppearance::builder()
            .classic(classic)
            .show_sun(show_sun)
            .show_moon(show_moon)
            .brightness(brightness)
            .phase(phase)
            .build();
        if dome.appearance == Some(appearance) {
            return;
        }
        dome.appearance = Some(appearance);
        let (star_gain, moon_gain) = if classic {
            (Self::CLASSIC_GAIN, Self::CLASSIC_GAIN)
        } else {
            (Self::STAR_GAIN, Self::MOON_GAIN)
        };
        let star = brightness * star_gain;
        // The inclined lunar orbit may be visible before the first stars appear.
        let shown = |on: bool| {
            if on {
                Visibility::Inherited
            } else {
                Visibility::Hidden
            }
        };
        for (entity, on) in [
            (dome.night[0], star > 0.),
            (dome.night[1], show_moon),
            (dome.sun, show_sun),
        ] {
            if let Ok((mut visibility, _)) = parts.get_mut(entity) {
                visibility.set_if_neq(shown(on));
            }
        }
        let stars = Color::linear_rgb(star, star, star);
        if materials
            .get(&dome.stars)
            .is_some_and(|material| material.base_color != stars)
            && let Some(mut material) = materials.get_mut(&dome.stars)
        {
            material.base_color = stars;
        }
        let moon = Color::linear_rgb(moon_gain, moon_gain, moon_gain);
        if materials
            .get(&dome.moon)
            .is_some_and(|material| material.base_color != moon)
            && let Some(mut material) = materials.get_mut(&dome.moon)
        {
            material.base_color = moon;
        }
        // Four phases to a row of the texture, two rows.
        let cell = Affine2::from_scale_angle_translation(
            Vec2::new(0.25, 0.5),
            0.,
            Vec2::new((phase % 4) as f32 * 0.25, (phase / 4) as f32 * 0.5),
        );
        if materials
            .get(&dome.moon)
            .is_some_and(|material| material.uv_transform != cell)
            && let Some(mut material) = materials.get_mut(&dome.moon)
        {
            material.uv_transform = cell;
            tracing::info!("moon phase {} on day {}", phase, sky.day_index());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::mesh::VertexAttributeValues;

    /// The classic sun sits on the dome at the sky frame's +Y, opposite the moon, facing
    /// the dome's center.
    #[test]
    fn sun_faces_the_dome_center_opposite_the_moon() {
        let mesh = SkyDome::sun();
        let positions = mesh
            .attribute(Mesh::ATTRIBUTE_POSITION)
            .and_then(|p| p.as_float3())
            .expect("positions");
        let center =
            positions.iter().map(|p| Vec3::from_array(*p)).sum::<Vec3>()
                / positions.len() as f32;
        let expected = SkyDome::FRAME * Vec3::new(0., SkyDome::RADIUS, 0.);
        assert!(center.distance(expected) < 1e-2, "center {center}");
        let Some(VertexAttributeValues::Float32x3(normals)) =
            mesh.attribute(Mesh::ATTRIBUTE_NORMAL)
        else {
            panic!("normals");
        };
        for normal in normals {
            let toward_center = -expected.normalize();
            assert!(Vec3::from_array(*normal).dot(toward_center) > 0.99);
        }
    }

    /// Every star lies on the same shell and has a finite, positive color.
    #[test]
    fn stars_lie_on_the_dome() {
        let stars = SkyDome::stars();
        let Some(positions) = stars
            .attribute(Mesh::ATTRIBUTE_POSITION)
            .and_then(|positions| positions.as_float3())
        else {
            panic!("stars have positions");
        };
        let Some(VertexAttributeValues::Float32x4(colors)) =
            stars.attribute(Mesh::ATTRIBUTE_COLOR)
        else {
            panic!("stellar magnitudes");
        };
        assert_eq!(colors.len(), positions.len());
        assert!(colors.iter().flatten().all(|v| v.is_finite() && *v > 0.));
        let stars = positions.len() / 4;
        assert_eq!(stars, SkyDome::STARS);
        for corner in positions {
            let distance = Vec3::from(*corner).length();
            assert!(
                (distance - SkyDome::RADIUS).abs() < SkyDome::RADIUS * 0.001,
                "{distance}"
            );
        }
    }
}
