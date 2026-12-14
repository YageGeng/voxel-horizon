//! A single dynamic draw for local precipitation and visible lightning. Drops
//! move in world space; moving the camera only wraps distant ones back into view.
use crate::sky::{RainRoofs, RainWindow, SkyColumns};
use bevy::{
    asset::RenderAssetUsages,
    camera::visibility::NoFrustumCulling,
    ecs::system::SystemParam,
    light::NotShadowCaster,
    mesh::{Indices, PrimitiveTopology, VertexAttributeValues},
    prelude::*,
};
use typed_builder::TypedBuilder;
use voxel_core::{DayTime, GameState, Lightning};
use voxel_render::{
    CameraEnvironment, CameraPose, CloudQuality, DayTimeVisuals, ShaderOptions,
    SkyFrame, WeatherFrame,
};

#[derive(Component)]
struct RainMesh;

/// A small deterministic stream for particle placement and lightning geometry.
struct Scatter(u32);

impl Scatter {
    /// Return a sample in [0, 1) without consuming any simulation randomness.
    fn fraction(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        (self.0 >> 8) as f32 / 16_777_216.
    }

    /// Subdivide each channel between fixed endpoints. Only lateral coordinates
    /// wander, so a stroke cannot pass below the authoritative ground height.
    #[expect(
        clippy::indexing_slicing,
        reason = "Both child slices share the interior midpoint of a segment with at least three samples."
    )]
    fn displace(&mut self, points: &mut [Vec3], spread: f32) {
        if points.len() < 3 {
            return;
        }
        let mid = points.len() / 2;
        points[mid] = (points[0] + points[points.len() - 1]) * 0.5
            + Vec3::new(self.fraction() - 0.5, 0., self.fraction() - 0.5)
                * spread;
        self.displace(&mut points[..=mid], spread * 0.59);
        self.displace(&mut points[mid..], spread * 0.59);
    }
}

/// One immutable point distribution with an integrated displacement. A weather
/// change updates velocity without teleporting every particle to a new phase.
#[derive(Default)]
struct Drops {
    sources: Vec<Vec3>,
    motion: Vec3,
    flutter: f32,
}

impl Drops {
    const SPAN: f32 = 38.;
    const MAX: usize = CloudQuality::Ultra.particles();

    /// A small integer sequence supplies the same dispersed volume for fixed camera renders.
    fn fill(&mut self) {
        let mut scatter = Scatter(0x61a4_7493);
        self.sources = (0..Self::MAX)
            .map(|_| {
                Vec3::new(
                    scatter.fraction(),
                    scatter.fraction(),
                    scatter.fraction(),
                ) * Self::SPAN
            })
            .collect();
    }

    /// Integrate displacement while keeping the phase continuous across
    /// weather changes. The same velocity sets the slant of rain streaks.
    fn advance(&mut self, delta: f32, weather: &WeatherFrame) -> Vec3 {
        if self.sources.is_empty() {
            self.fill();
        }
        let wind = weather.air.wind;
        let velocity = if weather.snowy {
            Vec3::new(wind.x * 0.46, -3.8, wind.y * 0.46)
        } else {
            Vec3::new(wind.x, -30., wind.y)
        };
        self.motion = (self.motion + delta * velocity)
            .rem_euclid(Vec3::splat(Self::SPAN));
        self.flutter =
            (self.flutter + delta * 1.7).rem_euclid(std::f32::consts::TAU);
        velocity
    }
}

#[derive(SystemParam, TypedBuilder)]
pub(super) struct Precipitation<'w, 's> {
    commands: Commands<'w, 's>,
    frame: Res<'w, WeatherFrame>,
    sky: Res<'w, SkyFrame>,
    day: Res<'w, DayTime>,
    time: Res<'w, Time<Virtual>>,
    columns: Res<'w, SkyColumns>,
    #[builder(default)]
    options: Option<Res<'w, ShaderOptions>>,
    meshes: ResMut<'w, Assets<Mesh>>,
    materials: ResMut<'w, Assets<StandardMaterial>>,
    cameras: Query<
        'w,
        's,
        (
            &'static Camera,
            &'static voxel_render::CameraPose,
            &'static CameraEnvironment,
        ),
        Without<RainMesh>,
    >,
    geometry: Query<
        'w,
        's,
        (
            &'static Mesh3d,
            &'static mut Transform,
            &'static mut Visibility,
        ),
        With<RainMesh>,
    >,
    drops: Local<'s, Drops>,
    roofs: Local<'s, RainRoofs>,
    last: Local<'s, Option<(RainFrame, Option<AssetId<Mesh>>)>>,
}

/// Geometry depends on the camera, precipitation and the visible strike.
/// Cloud advection, ambient humidity and audio exposure do not move vertices.
#[derive(Clone, Copy, PartialEq, TypedBuilder)]
struct RainFrame {
    camera: CameraPose,
    rain: f32,
    snowy: bool,
    #[builder(default)]
    strike: Option<(Lightning, i32, f32)>,
    velocity: Vec3,
    motion: Vec3,
    flutter: f32,
    light: f32,
    budget: usize,
}

impl Precipitation<'_, '_> {
    /// Combine the camera, active quality settings and local weather once.
    fn prepare_frame(&mut self, camera: CameraPose) -> RainFrame {
        let delta = if self.day.advance {
            self.time.delta_secs()
        } else {
            0.
        };
        let budget = self
            .options
            .as_deref()
            .filter(|opt| !opt.classic)
            .map_or(CloudQuality::Flat, |opt| opt.atmosphere.clouds)
            .particles();
        let weather = &self.frame;
        let velocity = self.drops.advance(delta, weather);
        // A bolt may land far beyond the rain volume. Only its actual
        // landing height affects the stroke, even if other maps change.
        let strike = weather.bolt.and_then(|bolt| {
            let y = self.columns.rain_height(bolt.point.into())?;
            Some((bolt, y, weather.flash))
        });
        RainFrame::builder()
            .camera(camera)
            .rain(weather.air.rain.sqrt())
            .snowy(weather.snowy)
            .strike(strike)
            .velocity(velocity)
            .motion(self.drops.motion)
            .flutter(if weather.snowy {
                self.drops.flutter
            } else {
                0.
            })
            .budget(budget)
            .light((1. - self.sky.night() * 0.76) + 3.6 * weather.flash)
            .build()
    }

    /// Wet frames reuse a single mesh handle. In dry weather there are no uploads
    /// or particle entities, and the last wet frame is excluded from rendering.
    pub(super) fn update(mut scene: Precipitation<'_, '_>) {
        let camera = scene.cameras.iter().find(|(c, _, _)| c.is_active);
        let visible =
            camera.filter(|(_, _, env)| !env.underwater && env.cave < 0.97);
        let Some((_, camera, _)) = visible.filter(|_| {
            scene.frame.air.rain > 0.015 || scene.frame.bolt.is_some()
        }) else {
            *scene.last = None;
            if let Ok((_, _, mut shown)) = scene.geometry.single_mut() {
                shown.set_if_neq(Visibility::Hidden);
            }
            return;
        };
        let camera = *camera;
        let frame = scene.prepare_frame(camera);
        let geometry = scene.geometry.single_mut().ok();
        let mut stamp =
            (frame, geometry.as_ref().map(|(handle, ..)| handle.id()));
        let same = *scene.last == Some(stamp);
        if same && !scene.columns.is_changed() {
            return;
        }
        let eye = camera.translation;
        let window = scene.columns.rain_window(eye);
        if !scene.roofs.refresh(&window) && same && frame.local_tails() {
            return;
        }
        let at = Transform::from_translation(eye);
        if let Some((handle, mut transform, mut shown)) = geometry {
            let Some(mut mesh) =
                scene.meshes.bypass_change_detection().get_mut(&handle.0)
            else {
                return;
            };
            // Hidden geometry needs no asset notification. Mark both the
            // mesh and its collection only when a draw will use the data.
            let visible = frame.write(
                mesh.bypass_change_detection(),
                &scene.drops.sources,
                window,
            );
            if visible {
                mesh.into_inner();
                scene.meshes.set_changed();
                transform.set_if_neq(at);
                shown.set_if_neq(Visibility::Inherited);
            } else {
                shown.set_if_neq(Visibility::Hidden);
            }
        } else if let Some(mesh) = frame.mesh(&scene.drops.sources, window) {
            stamp.1 = Some(scene.spawn(mesh, at));
        }
        *scene.last = Some(stamp);
    }

    /// Allocate the material and entity only for the first visible batch.
    fn spawn(&mut self, mesh: Mesh, at: Transform) -> AssetId<Mesh> {
        let material = self.materials.add(StandardMaterial {
            unlit: true,
            fog_enabled: false,
            alpha_mode: AlphaMode::Blend,
            cull_mode: None,
            ..default()
        });
        let handle = self.meshes.add(mesh);
        let id = handle.id();
        self.commands.spawn((
            RainMesh,
            Mesh3d(handle),
            MeshMaterial3d(material),
            Visibility::Inherited,
            at,
            NoFrustumCulling,
            NotShadowCaster,
            DespawnOnExit(GameState::InGame),
        ));
        id
    }
}

impl RainFrame {
    const TAIL_BASE: f32 = 0.0075;
    const TAIL_SCALE: f32 = 0.00023;

    /// A very high wind can carry a tail outside the nine tracked stacks.
    /// In that case any roof publication may affect the fallback lookup.
    fn local_tails(&self) -> bool {
        let longest = Self::TAIL_BASE + Drops::SPAN * Self::TAIL_SCALE;
        self.snowy
            || Drops::SPAN * 0.5
                + self.velocity.xz().abs().max_element() * longest
                < voxel_chunk::Chunk::SIZE as f32
    }

    /// A fully sheltered camera needs no mesh asset until rain becomes visible.
    fn mesh(&self, sources: &[Vec3], window: RainWindow<'_>) -> Option<Mesh> {
        let mut mesh = Mesh::new(
            PrimitiveTopology::TriangleList,
            RenderAssetUsages::default(),
        )
        .with_inserted_attribute(
            Mesh::ATTRIBUTE_POSITION,
            Vec::<[f32; 3]>::new(),
        )
        .with_inserted_attribute(Mesh::ATTRIBUTE_COLOR, Vec::<[f32; 4]>::new())
        .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, Vec::<[f32; 3]>::new())
        .with_inserted_indices(Indices::U32(Vec::new()));
        self.write(&mut mesh, sources, window).then_some(mesh)
    }

    /// Refill the existing CPU mesh directly. The normal and index prefixes
    /// depend only on quad count and therefore survive moving particles.
    fn write(
        &self,
        mesh: &mut Mesh,
        sources: &[Vec3],
        window: RainWindow<'_>,
    ) -> bool {
        let (mut positions, mut colors, mut normals) = (None, None, None);
        for (attribute, values) in mesh.attributes_mut() {
            match values {
                VertexAttributeValues::Float32x3(data) => {
                    if attribute.id == Mesh::ATTRIBUTE_POSITION.id {
                        positions = Some(data);
                    } else if attribute.id == Mesh::ATTRIBUTE_NORMAL.id {
                        normals = Some(data);
                    }
                },
                VertexAttributeValues::Float32x4(data)
                    if attribute.id == Mesh::ATTRIBUTE_COLOR.id =>
                {
                    colors = Some(data)
                },
                _ => {},
            }
        }
        let positions = positions.expect("rain vertex positions");
        let colors = colors.expect("rain vertex colors");
        positions.clear();
        colors.clear();
        let eye = self.camera.translation;
        let mut batch = Streaks::builder()
            .eye(eye)
            .columns(window)
            .right(*self.camera.right())
            .positions(positions)
            .colors(colors)
            .build();
        self.paint(&mut batch, sources);
        let count = batch.positions.len();
        normals
            .expect("rain vertex normals")
            .resize(count, Vec3::Y.to_array());
        let Some(Indices::U32(indices)) = mesh.indices_mut() else {
            unreachable!("rain quads always use u32 indices");
        };
        let quads = count / 4;
        indices.truncate(quads * 6);
        for q in indices.len() / 6..quads {
            indices.extend([0, 1, 2, 0, 2, 3].map(|i| q as u32 * 4 + i));
        }
        count != 0
    }

    /// Filter in squared distance before doing either roof lookup.
    fn paint(&self, batch: &mut Streaks<'_>, sources: &[Vec3]) {
        const NEAR_SQUARED: f32 = 1.5 * 1.5;
        // End the fade before the 19-block half-span wraps to the other side.
        const FAR_SQUARED: f32 = 350.;
        const _: () = assert!(FAR_SQUARED < Drops::SPAN * Drops::SPAN / 4.);
        let rain = self.rain;
        #[expect(
            clippy::cast_sign_loss,
            reason = "Rain is a fraction in 0..=1."
        )]
        let count = (self.budget as f32 * rain) as usize;
        let span = Vec3::splat(Drops::SPAN);
        let half = span * 0.5;
        let forward = *self.camera.forward();
        let up = *self.camera.up();
        for &source in sources.iter().take(count) {
            let mut relative = (source + self.motion - batch.eye + half)
                .rem_euclid(span)
                - half;
            if self.snowy {
                let phase = source.x * 2.3 + self.flutter;
                relative += Vec3::new(phase.cos(), 0., phase.sin()) * 0.65;
            }
            let distance_squared = relative.length_squared();
            if relative.dot(forward) < 0.5
                || !(NEAR_SQUARED..FAR_SQUARED).contains(&distance_squared)
            {
                continue;
            }
            let fade = ((distance_squared - NEAR_SQUARED) / 12.).min(1.);
            let opacity = fade * (1. - distance_squared / FAR_SQUARED) * rain;
            if self.snowy {
                batch.flake(
                    relative,
                    (0.022 + source.y * 0.00048) * up,
                    opacity,
                    self.light,
                );
            } else {
                batch.drop(
                    relative,
                    self.velocity
                        * (Self::TAIL_BASE + source.z * Self::TAIL_SCALE),
                    opacity,
                    self.light,
                );
            }
        }
        if let Some((bolt, y, flash)) = self.strike {
            batch.lightning(bolt, y, flash);
        }
    }
}

/// Positions are local to the moving eye. Rain collision uses the same absolute
/// map as direct skylight, including edits committed during the previous frame.
#[derive(TypedBuilder)]
struct Streaks<'a> {
    eye: Vec3,
    columns: RainWindow<'a>,
    right: Vec3,
    positions: &'a mut Vec<[f32; 3]>,
    colors: &'a mut Vec<[f32; 4]>,
}

impl Streaks<'_> {
    /// A camera-facing ribbon with an independently shaded head and tail.
    fn ribbon(&mut self, a: Vec3, b: Vec3, radius: f32, tint: Vec4) {
        let width = (b - a)
            .cross((a + b) * 0.5)
            .try_normalize()
            .unwrap_or(self.right)
            * radius;
        self.positions.extend(
            [a - width, a + width, b + width, b - width].map(|p| p.to_array()),
        );
        let tail = tint.with_w(tint.w * 0.43).to_array();
        self.colors
            .extend([tint.to_array(), tint.to_array(), tail, tail]);
    }

    /// Reject unknown or covered cells. Snow is nearly square and much slower than rain.
    fn flake(&mut self, p: Vec3, offset: Vec3, opacity: f32, light: f32) {
        let world = self.eye + p;
        if self
            .columns
            .rain_height(world.xz().floor().as_ivec2())
            .is_some_and(|y| world.y > y as f32)
        {
            self.ribbon(
                p - offset,
                p + offset,
                offset.length(),
                Vec4::new(0.97 * light, light, 1.12 * light, opacity),
            );
        }
    }

    /// Clip both ends of the slanted streak. A crossing of the topmost roof,
    /// canopy or water surface produces a short pair of splash droplets.
    fn drop(&mut self, p: Vec3, step: Vec3, opacity: f32, light: f32) {
        let world = self.eye + p;
        let roof =
            |at: Vec3| self.columns.rain_height(at.xz().floor().as_ivec2());
        let Some(head) = roof(world) else {
            return;
        };
        let Some(tail) = roof(world - step) else {
            return;
        };
        let floor = head.max(tail) as f32;
        let tint = Vec4::new(0.58 * light, 0.78 * light, light, opacity * 0.56);
        if world.y >= floor {
            self.ribbon(p, p - step, 0.008, tint);
        } else if head == tail && world.y - step.y > floor {
            let impact = p - step * ((world.y - floor) / step.y);
            for side in [-0.075, 0.075] {
                self.ribbon(
                    impact,
                    impact + self.right * side + Vec3::Y * 0.087,
                    0.014,
                    tint,
                );
            }
        }
    }

    /// Give adjacent segments the same join positions. The center fades into
    /// a wide, blue halo without hard-edged rectangles at the bends.
    fn channel(&mut self, path: &[Vec3], widths: Vec2, strength: f32) {
        const PROFILE: [(f32, f32); 7] = [
            (-12., 0.),
            (-3., 0.024),
            (-1., 0.26),
            (0., 1.),
            (1., 0.26),
            (3., 0.024),
            (12., 0.),
        ];
        let tint = |alpha| [8., 10., 21., strength * alpha];
        let mut side = self.right;
        let mut start = Vec3::ZERO;
        for (i, &[a, b]) in path.array_windows().enumerate() {
            let mut normal = (b - a).cross(a).try_normalize().unwrap_or(side);
            if normal.dot(side) < 0. {
                normal = -normal;
            }
            if i == 0 {
                start = normal * widths.x;
            }
            let t = (i + 1) as f32 / (path.len() - 1) as f32;
            let end = normal * widths.x.lerp(widths.y, t);
            for &[(l, low), (r, high)] in PROFILE.array_windows() {
                self.positions.extend(
                    [a + start * l, a + start * r, b + end * r, b + end * l]
                        .map(|p| p.to_array()),
                );
                self.colors.extend([
                    tint(low),
                    tint(high),
                    tint(high),
                    tint(low),
                ]);
            }
            side = normal;
            start = end;
        }
    }

    /// The strike seed fixes every fork for both pulses and for other viewers.
    /// Only the billboards turn to face the camera. Remote strikes light the sky.
    fn lightning(&mut self, bolt: Lightning, y: i32, flash: f32) {
        let point = IVec2::from_array(bolt.point);
        let foot =
            Vec3::new(point.x as f32 + 0.5, y as f32, point.y as f32 + 0.5)
                - self.eye;
        let seed = bolt.tick as u32
            ^ (bolt.tick >> 32) as u32
            ^ point.x.cast_unsigned().rotate_left(9)
            ^ point.y.cast_unsigned().rotate_left(20);
        let mut scatter = Scatter(seed.max(1));
        let mut stroke = [foot; 257];
        stroke[256] += Vec3::Y * 300.;
        scatter.displace(&mut stroke, 48.);
        let strength = (flash * 3.5).min(1.);
        self.channel(&stroke, Vec2::new(0.14, 0.22), strength);
        for &bud in stroke.iter().skip(13).step_by(18) {
            let angle = scatter.fraction() * std::f32::consts::TAU;
            let span =
                (bud.y - foot.y).min(28.) * (0.55 + 0.38 * scatter.fraction());
            let mut fork = [bud; 17];
            fork[16] += Vec3::new(angle.cos(), -0.75, angle.sin()) * span;
            scatter.displace(&mut fork, span * 0.52);
            self.channel(&fork, Vec2::new(0.066, 0.), strength * 0.69);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Preserve strike endpoints, continuous joins, taper and repeatability even
    /// when the camera lies on the discharge axis.
    #[test]
    fn a_return_stroke_follows_a_continuous_seeded_path() {
        let end = Vec3::Y * 300.;
        let mut path = [Vec3::ZERO; 257];
        path[256] = end;
        let mut replay = path;
        Scatter(67).displace(&mut path, 48.);
        Scatter(67).displace(&mut replay, 48.);
        assert_eq!(path, replay);
        assert_eq!((path[0], path[256]), (Vec3::ZERO, end));
        assert!(path.array_windows().all(|[a, b]| b.y > a.y));
        assert!(path.iter().any(|p| p.xz().length() > 2.));
        let columns = SkyColumns::default();
        let mut positions = Vec::new();
        let mut colors = Vec::new();
        let mut batch = Streaks::builder()
            .eye(Vec3::ZERO)
            .columns(columns.rain_window(Vec3::ZERO))
            .right(Vec3::X)
            .positions(&mut positions)
            .colors(&mut colors)
            .build();
        batch.channel(&path, Vec2::new(0.14, 0.), 1.);
        assert!(
            batch
                .positions
                .iter()
                .all(|v| Vec3::from_array(*v).is_finite())
        );
        assert_eq!(batch.positions.len(), batch.colors.len());
        // Each segment has six strips, laid out as independent indexed quads.
        let strips = batch.positions.as_chunks::<24>().0;
        assert_eq!(strips.len(), path.len() - 1);
        for [left, right] in strips.array_windows() {
            for i in (0..24).step_by(4) {
                assert_eq!(left[i + 2], right[i + 1]);
                assert_eq!(left[i + 3], right[i]);
            }
        }
        assert_eq!(strips.last().unwrap()[2], end.to_array());
    }
}
