//! The stars and the moon the vanilla game draws over its sky, on a dome that follows the camera and
//! turns with the time of day. Both add their light over the atmosphere's sky and behind
//! all terrain.

use std::f32::consts::{FRAC_1_SQRT_2, TAU};

use bevy::asset::RenderAssetUsages;
use bevy::camera::visibility::NoFrustumCulling;
use bevy::image::{ImageLoaderSettings, ImageSampler};
use bevy::light::NotShadowCaster;
use bevy::math::Affine2;
use bevy::mesh::{Indices, PrimitiveTopology};
use bevy::prelude::*;
use voxel_assets::GameState;

use super::{CameraEnvironment, DayTime};

/// The dome of stars and the moon, with the materials whose color and phase it updates.
#[derive(Component)]
pub(crate) struct SkyDome {
    /// The stars' material, as bright as vanilla `visual/star_brightness`.
    stars: Handle<StandardMaterial>,
    /// The moon's material, showing one cell of the phases texture.
    moon: Handle<StandardMaterial>,
}

impl SkyDome {
    /// Distance of the stars and the moon, beyond any loaded terrain so that terrain hides
    /// them; vanilla draws them at 100, so sizes scale by a hundredth of it.
    const RADIUS: f32 = 4096.;
    /// Vanilla sky frame faces its sun along +Y after turning -90° about Y; the stars and
    /// the moon are built in that frame so they keep their vanilla places around the sun.
    const FRAME: Quat = Quat::from_xyzw(0., -FRAC_1_SQRT_2, 0., FRAC_1_SQRT_2);
    /// Linear brightness of a star per unit of the vanilla star brightness, so a full night's
    /// stars read like vanilla half-white ones after tone mapping.
    const STAR_GAIN: f32 = 0.6;
    /// Linear brightness of the moon's texture, so it reads near white after tone mapping
    /// like vanilla.
    const MOON_GAIN: f32 = 2.;

    /// Stars made the way the vanilla game makes them, from a fixed seed so every world shares one sky:
    /// 1500 tries, keeping points inside the unit ball but not at its center, each a square
    /// of side 0.3 to 0.5 at distance 100 facing the center, turned by a random angle.
    fn stars() -> Mesh {
        let mut random = fastrand::Rng::with_seed(10_842);
        let mut positions = Vec::new();
        let mut normals = Vec::new();
        for _ in 0..1500 {
            let point = Vec3::new(
                random.f32() * 2. - 1.,
                random.f32() * 2. - 1.,
                random.f32() * 2. - 1.,
            );
            let half = (0.15 + random.f32() * 0.1) * Self::RADIUS / 100.;
            let length = point.length();
            if length <= 0.01 || length >= 1. {
                continue;
            }
            let center = point / length * Self::RADIUS;
            let spin = random.f32() * TAU;
            // JOML's `rotateTowards(-center, up)`: local +Z faces the center.
            let facing = -center.normalize();
            let side = Vec3::Y.cross(facing).normalize();
            let turn = Mat3::from_cols(side, facing.cross(side), facing)
                * Mat3::from_rotation_z(-spin);
            for (x, y) in
                [(half, -half), (half, half), (-half, half), (-half, -half)]
            {
                positions
                    .push(Self::FRAME * (turn * Vec3::new(x, y, 0.) + center));
                normals.push(Self::FRAME * facing);
            }
        }
        Self::quads(positions, normals, None)
    }

    /// Vanilla moon: a square of half-width 20 at distance 100 opposite the sun, mapped to
    /// one phase cell, which [`StandardMaterial::uv_transform`] picks.
    fn moon() -> Mesh {
        let half = 0.2 * Self::RADIUS;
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
            }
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
        let phases = assets
            .load_builder()
            .with_settings(|settings: &mut ImageLoaderSettings| {
                settings.sampler = ImageSampler::nearest();
            })
            .load(
                "content/assets/horizon/textures/environment/moon_phases.png",
            );
        if let Some(mut image) = images.get_mut(&phases) {
            image.sampler = ImageSampler::nearest();
        }
        let stars = materials.add(glow(Color::BLACK, None));
        let moon = materials.add(glow(
            Color::linear_rgb(
                Self::MOON_GAIN,
                Self::MOON_GAIN,
                Self::MOON_GAIN,
            ),
            Some(phases),
        ));
        let mut part = |mesh: Mesh, material: &Handle<StandardMaterial>| {
            (
                Mesh3d(meshes.add(mesh)),
                MeshMaterial3d(Handle::clone(material)),
                NotShadowCaster,
                // The dome lies beyond the cameras' far plane, which culling would honor.
                NoFrustumCulling,
            )
        };
        let star_part = part(Self::stars(), &stars);
        let moon_part = part(Self::moon(), &moon);
        commands.spawn((
            Self { stars, moon },
            Transform::default(),
            Visibility::default(),
            DespawnOnExit(GameState::InGame),
            children![star_part, moon_part],
        ));
        tracing::info!("sky dome spawned with stars and the moon");
    }

    /// Centers the dome on the active world camera every frame. When the clock moved, or
    /// the dome is new, it also turns the dome to the time of day, hides it by day, and
    /// updates the stars' brightness and the moon's phase when they change.
    pub(crate) fn follow(
        time: Res<'_, DayTime>,
        cameras: Query<
            '_,
            '_,
            (&Camera, &GlobalTransform),
            With<CameraEnvironment>,
        >,
        dome: Single<'_, '_, (Ref<'_, Self>, &mut Transform, &mut Visibility)>,
        mut materials: ResMut<'_, Assets<StandardMaterial>>,
    ) {
        let (dome, mut transform, mut visibility) = dome.into_inner();
        if let Some((_, camera)) =
            cameras.iter().find(|(camera, _)| camera.is_active)
        {
            transform.translation = camera.translation();
        }
        if !time.is_changed() && !dome.is_added() {
            return;
        }
        transform.rotation = time.sky_rotation();
        let star = time.star_brightness() * Self::STAR_GAIN;
        // While the stars are out the moon is below the horizon, so by day nothing shows.
        visibility.set_if_neq(if star > 0. {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        });
        let stars = Color::linear_rgb(star, star, star);
        if materials
            .get(&dome.stars)
            .is_some_and(|material| material.base_color != stars)
            && let Some(mut material) = materials.get_mut(&dome.stars)
        {
            material.base_color = stars;
        }
        // Four phases to a row of the texture, two rows.
        let phase = time.moon_phase();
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
            tracing::info!(
                "moon phase {} on day {}",
                phase,
                time.ticks / DayTime::DAY
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// About the ball's share of the cube, π/6, of the 1500 tries become stars, and every
    /// star lies on the dome.
    #[test]
    fn stars_lie_on_the_dome() {
        let stars = SkyDome::stars();
        let Some(positions) = stars
            .attribute(Mesh::ATTRIBUTE_POSITION)
            .and_then(|positions| positions.as_float3())
        else {
            panic!("stars have positions");
        };
        let stars = positions.len() / 4;
        assert!((700..=870).contains(&stars), "{stars} stars");
        for corner in positions {
            let distance = Vec3::from(*corner).length();
            assert!(
                (distance - SkyDome::RADIUS).abs() < SkyDome::RADIUS * 0.001,
                "{distance}"
            );
        }
    }
}
