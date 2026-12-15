//! The ambient light model: sky light scales only ambient light, sunlight follows the
//! shadows, past the shadow cascades sky light returns, caves keep a dim blue floor and
//! block light dims under the daytime sky.

use bevy::light::{CascadeShadowConfig, CascadeShadowConfigBuilder};
use voxel_core::GameState;
use voxel_render::{ShaderOptions, ShaderProfile};

use super::fog::solid_environment;
use super::optics::{ABOVE, Frames, horizontal, mean};
use super::*;

/// Sun illuminance that keeps lit white below the 8-bit target's saturation at EV 13.
pub(super) const SUN: f32 = 10_000.;
/// Corners of the ground the top-down eye sees, in blocks from the origin.
const REACH: f32 = 2.4;
/// Sample points on the ground: the top (z < 0) and bottom quadrants of the shaded (x < 0)
/// and sunlit halves.
pub(super) const SHADE_TOP: Vec3 = Vec3::new(-1.2, 0., -1.2);
pub(super) const SHADE_BOTTOM: Vec3 = Vec3::new(-1.2, 0., 1.2);
pub(super) const SUN_TOP: Vec3 = Vec3::new(1.2, 0., -1.2);
pub(super) const SUN_BOTTOM: Vec3 = Vec3::new(1.2, 0., 1.2);

/// Brightness of a linear color.
fn brightness(color: Vec3) -> f32 {
    color.element_sum() / 3.
}

/// A white ground quadrant around `point`, lit by `sky` and `lamp` levels, shaded by Bevy's
/// PBR light unless `unshaded`, like a plant.
pub(super) fn quadrant(
    point: Vec3,
    sky: u16,
    lamp: u16,
    unshaded: bool,
) -> (Vec2, Vec2, f32, PackedVertex) {
    let x = if point.x < 0. { -REACH..0. } else { 0. ..REACH };
    let z = if point.z < 0. { -REACH..0. } else { 0. ..REACH };
    let vertex = PackedVertex::builder()
        .layer(PLAIN)
        .light(light((15 - sky) << 4 | lamp))
        .paint(if unshaded { UNSHADED } else { 0 })
        .build();
    (
        Vec2::new(x.start, z.start),
        Vec2::new(x.end, z.end),
        0.,
        vertex,
    )
}

impl Scene {
    /// The top-down optics scene lit by a sun shining straight down with `lux`.
    pub(super) fn ambient(lux: f32) -> Self {
        let mut scene = Self::optics();
        scene.aim_sun(Vec3::NEG_Y, Vec3::NEG_Z);
        scene.sun(|sun| sun.illuminance = lux);
        scene
    }

    /// Edits every sun.
    pub(super) fn sun(&mut self, edit: impl Fn(&mut DirectionalLight)) {
        let world = self.app.world_mut();
        for mut sun in world.query::<&mut DirectionalLight>().iter_mut(world) {
            edit(&mut sun);
        }
    }

    /// Spawns ground `quadrants` as one terrain mesh.
    pub(super) fn spawn_ground(
        &mut self,
        quadrants: &[(Vec2, Vec2, f32, PackedVertex)],
    ) {
        self.spawn_voxels(horizontal(quadrants, ABOVE), false);
    }

    /// A plate above the eye, out of its sight, that shades the ground at x < 0.
    pub(super) fn shade_left(&mut self) {
        let world = self.app.world_mut();
        let material = world.resource_mut::<Assets<StandardMaterial>>().add(
            StandardMaterial {
                unlit: true,
                ..default()
            },
        );
        let mesh = world
            .resource_mut::<Assets<Mesh>>()
            .add(Cuboid::new(8., 0.5, 16.));
        world.spawn((
            Mesh3d(mesh),
            MeshMaterial3d(material),
            Transform::from_xyz(-4., 10., 0.),
        ));
    }

    /// Mean linear color around each of `points` in every view, in view order.
    pub(super) fn ground(
        &mut self,
        label: &str,
        points: &[Vec3],
    ) -> Vec<(String, Vec<Vec3>)> {
        // Render once so the viewport is sized before projecting the points.
        let frames: Frames = self.frames(label);
        let pixels: Vec<UVec2> =
            points.iter().map(|point| self.screen(*point)).collect();
        frames
            .into_iter()
            .map(|(view, frame)| {
                let colors = pixels
                    .iter()
                    .map(|p| mean(&frame, p.x - 4..p.x + 5, p.y - 4..p.y + 5))
                    .collect();
                (view, colors)
            })
            .collect()
    }
}

/// Switching BRDFs changes the sunlit highlight but never the ambient
/// response of otherwise identical geometry hidden under the same roof.
#[test]
#[ignore = "requires a graphics adapter; run with --ignored"]
fn terrain_models_change_the_beam_but_keep_lit_and_shaded_regions_separate() {
    use voxel_render::TerrainLighting;

    let mut scene = Scene::ambient(SUN);
    scene.shade_left();
    scene.spawn_ground(&[
        quadrant(SHADE_TOP, 15, 0, false),
        quadrant(SUN_TOP, 15, 0, false),
    ]);
    let samples = [Vec3::new(0.5, 0., -0.5), SHADE_TOP];
    let [lambert, blinn, ashikhmin] = [
        TerrainLighting::Lambertian,
        TerrainLighting::BlinnPhong,
        TerrainLighting::Ashikhmin,
    ]
    .map(|model| {
        scene.compile(|features| features.terrain = model);
        scene.ground(&format!("{model:?}"), &samples)
    });
    for ((view, base), ((_, soft), (_, glossy))) in
        lambert.iter().zip(blinn.iter().zip(&ashikhmin))
    {
        let [l, b, a] =
            [base, soft, glossy].map(|pixels| brightness(pixels[0]));
        assert!(
            l > 0.1 && b > l + 0.002 && a > b + 0.008,
            "{view} Lambert {l}, Blinn-Phong {b}, Ashikhmin {a}"
        );
        assert!(
            base[1].abs_diff_eq(soft[1], 0.002)
                && base[1].abs_diff_eq(glossy[1], 0.002),
            "{view} shielded terrain changed with the sun response"
        );
        assert!(brightness(base[1]) < l * 0.75, "{view} no shadow");
    }
}

/// A sunlit PBR face is as bright with little sky light as under open sky: sky light no
/// longer dims direct sunlight, only the ambient light.
#[test]
#[ignore = "requires a graphics adapter; run with --ignored"]
fn sunlit_faces_ignore_sky_level() {
    let mut scene = Scene::ambient(SUN);
    scene.spawn_ground(&[
        quadrant(SUN_TOP, 4, 0, false),
        quadrant(SUN_BOTTOM, 15, 0, false),
    ]);
    for (view, colors) in scene.ground("sky 4 and 15", &[SUN_TOP, SUN_BOTTOM]) {
        let (low, open) = (brightness(colors[0]), brightness(colors[1]));
        assert!(open > 0.1 && open < 0.9, "{view}: open ground {open}");
        assert!(
            (low - open).abs() < 0.02,
            "{view}: sky 4 {low}, sky 15 {open}"
        );
    }
}

/// Without a shadow map, sky light is all that keeps the sun out of caves: a face without
/// sky light stays as dark as with the sun gone.
#[test]
#[ignore = "requires a graphics adapter; run with --ignored"]
fn without_shadows_deep_caves_stay_dark() {
    let mut scene = Scene::ambient(SUN);
    scene.cast_shadows(false);
    scene.spawn_ground(&[
        quadrant(SUN_TOP, 0, 0, false),
        quadrant(SUN_BOTTOM, 15, 0, false),
    ]);
    let lit = scene.ground("sun without shadows", &[SUN_TOP, SUN_BOTTOM]);
    scene.sun(|sun| sun.illuminance = 0.);
    let dark = scene.ground("sun gone", &[SUN_TOP]);
    for ((view, lit), (_, dark)) in lit.iter().zip(&dark) {
        assert!(brightness(lit[1]) > 0.1, "{view}: open ground {}", lit[1]);
        assert!(
            lit[0].abs_diff_eq(dark[0], 0.002),
            "{view}: cave floor {} in the sun, {} without",
            lit[0],
            dark[0]
        );
    }
}

/// At noon a plant in the shade keeps the daytime sky's light, about as bright as the PBR
/// ground in the same shade, which the sky's environment light reaches.
#[test]
#[ignore = "requires a graphics adapter; run with --ignored"]
fn shaded_plants_match_shaded_ground() {
    let mut scene = Scene::ambient(SUN);
    let cameras: Vec<_> = scene.views.iter().map(|(_, c, _)| *c).collect();
    for camera in cameras {
        let world = scene.app.world_mut();
        let environment = solid_environment(world);
        world.entity_mut(camera).insert(environment);
    }
    scene.shade_left();
    scene.spawn_ground(&[
        quadrant(SHADE_TOP, 15, 0, true),
        quadrant(SHADE_BOTTOM, 15, 0, false),
    ]);
    for (view, colors) in scene.ground("shade", &[SHADE_TOP, SHADE_BOTTOM]) {
        let (plant, ground) = (brightness(colors[0]), brightness(colors[1]));
        assert!(
            plant > 0.05 && ground > 0.05,
            "{view}: plant {plant}, ground {ground}"
        );
        let ratio = plant / ground;
        assert!(
            (0.6..1.6).contains(&ratio),
            "{view}: plant {plant}, ground {ground}"
        );
    }
}

/// Faces without PBR light, like plants, darken in the sun's shadow.
#[test]
#[ignore = "requires a graphics adapter; run with --ignored"]
fn unshaded_faces_take_shadows() {
    let mut scene = Scene::ambient(SUN);
    scene.shade_left();
    scene.spawn_ground(&[
        quadrant(SHADE_TOP, 15, 0, true),
        quadrant(SUN_TOP, 15, 0, true),
    ]);
    for (view, colors) in scene.ground("plants", &[SHADE_TOP, SUN_TOP]) {
        let (shade, sun) = (brightness(colors[0]), brightness(colors[1]));
        assert!(shade < 0.8 * sun, "{view}: shade {shade}, sun {sun}");
    }
}

/// Where no sky light reaches, a dim blue light remains, as bright as the cave brightness
/// option asks; the option takes effect while the clock stands still.
#[test]
#[ignore = "requires a graphics adapter; run with --ignored"]
fn caves_keep_a_dim_blue_floor() {
    let mut scene = Scene::ambient(0.);
    scene.spawn_ground(&[quadrant(SUN_TOP, 0, 0, false)]);
    // The medium preset, the cheapest with the detailed ambient light that holds cave light.
    let mut options = ShaderProfile::Medium.options();
    options.lighting.cave_brightness = 1.;
    // Native resolution, so the view renders straight into the readback target.
    options.post.render_scale = 1.;
    let world = scene.app.world_mut();
    world.insert_resource(State::new(GameState::InGame));
    world.insert_resource(options);
    // The options tone-map with ACES, whose toe leaves about an eighth of the floor's
    // `CAVE_LIGHT`, 0.012 to 0.016, while no cave light stays black.
    for (view, colors) in scene.ground("cave light", &[SUN_TOP]) {
        let floor = colors[0];
        assert!(brightness(floor) > 0.001, "{view}: cave floor {floor}");
        assert!(floor.z > floor.x, "{view}: cave floor {floor} is not blue");
    }
    scene
        .app
        .world_mut()
        .resource_mut::<ShaderOptions>()
        .lighting
        .cave_brightness = 0.;
    for (view, colors) in scene.ground("no cave light", &[SUN_TOP]) {
        assert!(
            brightness(colors[0]) < 0.0005,
            "{view}: cave floor {}",
            colors[0]
        );
    }
}

/// Past the last shadow cascade sky light returns as `sky⁸`, so a buried face the shadow
/// map no longer covers does not light up.
#[test]
#[ignore = "requires a graphics adapter; run with --ignored"]
fn beyond_the_shadows_sky_light_returns() {
    let mut scene = Scene::ambient(SUN);
    // One cascade ending 3 blocks from the eye, which stands 6 above the ground.
    let world = scene.app.world_mut();
    for mut cascades in
        world.query::<&mut CascadeShadowConfig>().iter_mut(world)
    {
        *cascades = CascadeShadowConfigBuilder {
            num_cascades: 1,
            minimum_distance: 0.1,
            maximum_distance: 3.,
            first_cascade_far_bound: 3.,
            overlap_proportion: 0.2,
        }
        .build();
    }
    scene.spawn_ground(&[
        quadrant(SUN_TOP, 8, 0, false),
        quadrant(SUN_BOTTOM, 15, 0, false),
    ]);
    for (view, colors) in
        scene.ground("beyond the cascades", &[SUN_TOP, SUN_BOTTOM])
    {
        let (low, open) = (brightness(colors[0]), brightness(colors[1]));
        assert!(open > 0.1, "{view}: open ground {open}");
        assert!(low < 0.5 * open, "{view}: sky 8 {low}, sky 15 {open}");
    }
}

/// Under the daytime sky block light dims: the same lamp lights an open face less than a
/// face without sky light.
#[test]
#[ignore = "requires a graphics adapter; run with --ignored"]
fn lamps_dim_under_the_daytime_sky() {
    let mut scene = Scene::ambient(0.);
    scene.spawn_ground(&[
        quadrant(SUN_TOP, 15, 15, false),
        quadrant(SUN_BOTTOM, 0, 15, false),
    ]);
    for (view, colors) in scene.ground("lamps", &[SUN_TOP, SUN_BOTTOM]) {
        let (open, sealed) = (brightness(colors[0]), brightness(colors[1]));
        assert!(sealed > 0.1, "{view}: sealed lamp {sealed}");
        assert!(open < 0.8 * sealed, "{view}: open {open}, sealed {sealed}");
    }
}

/// Without the detailed ambient light, integrated GPUs keep the old cell light, which dims
/// the sun by the squared sky light: (4 / 15)² of the open ground's light.
#[test]
#[ignore = "requires a graphics adapter; run with --ignored"]
fn old_model_dims_sunlight_by_sky_light() {
    let mut scene = Scene::ambient(SUN);
    scene.compile(|features| features.ambient = false);
    scene.spawn_ground(&[
        quadrant(SUN_TOP, 4, 0, false),
        quadrant(SUN_BOTTOM, 15, 0, false),
    ]);
    for (view, colors) in scene.ground("old model", &[SUN_TOP, SUN_BOTTOM]) {
        let (low, open) = (brightness(colors[0]), brightness(colors[1]));
        assert!(open > 0.1, "{view}: open ground {open}");
        assert!(low < 0.2 * open, "{view}: sky 4 {low}, sky 15 {open}");
    }
}

/// A clear observer sees an up-sun storm shadow, but not one cast by the
/// same cloud behind the receiver. No local precipitation or cascades are needed.
#[test]
#[ignore = "requires a graphics adapter; run with --ignored"]
fn distant_cloud_shadow_follows_the_projected_light_ray() {
    use voxel_core::{
        Weather, WeatherCell, WeatherGrid, WeatherKey, WeatherKind,
    };
    use voxel_render::ForecastCache;

    let mut scene = Scene::ambient(2. * SUN);
    scene.aim_sun(Vec3::new(-1.25, -1., 0.), Vec3::Y);
    scene.spawn_ground(&[quadrant(SUN_BOTTOM, 15, 0, false)]);
    let shadow = |scene: &mut Scene, center, x, label| {
        let key = WeatherKey {
            center: [center, 0],
            start: 0,
        };
        let storm = Weather::from(WeatherKind::Storm);
        let grid = WeatherGrid::gather(key, |cell| {
            if cell.x == x {
                WeatherCell {
                    now: storm.into(),
                    next: storm.into(),
                    strike: None,
                }
            } else {
                WeatherCell::default()
            }
        });
        assert_eq!(grid.sample(default(), 0.), Weather::default());
        scene
            .app
            .world_mut()
            .resource_mut::<ForecastCache>()
            .install(Some(Box::new(grid)));
        scene.ground(label, &[SUN_BOTTOM])
    };
    let west = shadow(&mut scene, 0, -2, "bank to the west");
    let east = shadow(&mut scene, 0, 1, "bank blocking the sun");
    // With a delayed window the projected point lands on its final texel.
    // A clamped storm must fade out instead of repeating beyond that column.
    let edge = shadow(&mut scene, -4, 1, "stale eastern edge");
    for (((view, bright), (_, shaded)), (_, faded)) in
        west.iter().zip(&east).zip(&edge)
    {
        let lit = brightness(bright[0]);
        assert!(
            lit > 0.1 && brightness(shaded[0]) < lit * 0.65,
            "{view} {bright:?} vs {shaded:?}"
        );
        assert!(
            bright[0].abs_diff_eq(faded[0], 0.018),
            "{view} {bright:?} vs {faded:?}"
        );
    }
}

/// A remote mountain can occlude a sunlit surface even when it is outside the
/// local shadow cascades. Eviction must restore both the GPU map and lighting.
#[test]
#[ignore = "requires a graphics adapter; run with --ignored"]
fn remote_mountain_shadow_clears_on_tile_eviction() {
    use voxel_render::{BorderFog, HeightMap, HeightPatch};
    let mut scene = Scene::ambient(2. * SUN);
    scene.aim_sun(Vec3::new(-1., -0.46, 0.), Vec3::Y);
    scene.spawn_ground(&[quadrant(SUN_BOTTOM, 15, 0, false)]);
    scene.write_fog(
        TerrainFog::builder()
            .border(BorderFog {
                start: 768.,
                end: 1024.,
            })
            .build(),
    );
    let ridge = |scene: &mut Scene, present: bool| {
        scene.app.world_mut().resource_scope(
            |world, mut map: Mut<'_, HeightMap>| {
                map.begin_frame();
                let mut images = world.resource_mut::<Assets<Image>>();
                // The origin lies at the edge of two tiles. Fill both so a filter
                // footprint can never dilute the artificial ridge with unloaded space.
                for z in [-1, 0] {
                    let patch = present.then(|| {
                        std::iter::repeat_n((310, 0), HeightPatch::SIDE.pow(2))
                            .collect()
                    });
                    map.replace(&mut images, IVec2::new(1, z), patch);
                }
            },
        );
    };
    let before = scene.ground("open valley", &[SUN_BOTTOM]);
    ridge(&mut scene, true);
    let blocked = scene.ground("ridge to the east", &[SUN_BOTTOM]);
    ridge(&mut scene, false);
    let after = scene.ground("ridge evicted", &[SUN_BOTTOM]);
    for (((view, bright), (_, dark)), (_, restored)) in
        before.iter().zip(&blocked).zip(&after)
    {
        let lit = brightness(bright[0]);
        assert!(lit > 0.1, "{view} received {lit}");
        assert!(
            brightness(dark[0]) < lit * 0.72,
            "{view} ridge {:?}, open {lit}",
            dark[0]
        );
        assert!(
            (brightness(restored[0]) - lit).abs() < 0.018,
            "{view} cleared to {:?}, open {lit}",
            restored[0]
        );
    }
}
