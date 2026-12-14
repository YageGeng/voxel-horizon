//! Colored block light: light sources flood their colors through the volume around the eye,
//! which tints block light; outside it, or while it is off, block light keeps its warm color.

use std::sync::Arc;

use voxel_render::{ColoredLightVolume, LightCodes, StateLight};

use super::ambient::quadrant;
use super::*;

/// Ground points near the red source and near the blue one.
const RED_POINT: Vec3 = Vec3::new(-1.2, 0., -1.2);
const BLUE_POINT: Vec3 = Vec3::new(1.2, 0., 1.2);
/// Codes of the test states: air, stone and the two sources.
const AIR: u8 = 0;
const STONE: u8 = 1;
const RED: u8 = 2;
const BLUE: u8 = 3;

/// Light sources of the test volume, at cells beside the ground under the eye.
#[derive(Clone, Copy)]
struct Sources {
    red: Option<IVec3>,
    blue: Option<IVec3>,
}

impl Sources {
    /// A red source over the red point and a blue one over the blue point.
    const BOTH: Self = Self {
        red: Some(IVec3::new(-2, 0, -2)),
        blue: Some(IVec3::new(1, 0, 1)),
    };

    /// The codes of `chunk`'s cells: stone below y = 0, air above, and the sources.
    fn chunk(self, chunk: IVec3) -> Arc<[u8]> {
        (0..32 * 32 * 32)
            .map(|i| {
                let local = IVec3::new(i % 32, i / 1024, i / 32 % 32);
                let cell = chunk * 32 + local;
                if Some(cell) == self.red {
                    RED
                } else if Some(cell) == self.blue {
                    BLUE
                } else if cell.y < 0 {
                    STONE
                } else {
                    AIR
                }
            })
            .collect()
    }
}

impl Scene {
    /// The dark top-down ground lit only by block light of level 12, sky 0.
    fn lamps() -> Self {
        let mut scene = Self::ambient(0.);
        let ground = [
            ambient::SHADE_TOP,
            ambient::SHADE_BOTTOM,
            ambient::SUN_TOP,
            ambient::SUN_BOTTOM,
        ]
        .map(|point| quadrant(point, 0, 12, false));
        scene.spawn_ground(&ground);
        scene
    }

    /// A near colored light volume around the eye holding `sources`.
    fn light_volume(&mut self, sources: Sources) {
        let state = |occluder, level, color| StateLight {
            occluder,
            level,
            color,
        };
        let codes: LightCodes = [
            state(false, 0, Vec3::ONE),
            state(true, 0, Vec3::ONE),
            state(false, 15, Vec3::X),
            state(false, 15, Vec3::Z),
        ]
        .into_iter()
        .collect();
        let mut volume = ColoredLightVolume::builder()
            .extent(UVec3::new(128, 64, 128))
            .codes(codes)
            .build();
        for chunk in volume.recenter(super::optics::ABOVE) {
            volume.write_chunk(chunk, sources.chunk(chunk));
        }
        self.app.insert_resource(volume);
    }

    /// Writes `sources` into every chunk of the volume again.
    fn relight_volume(&mut self, sources: Sources) {
        let mut volume =
            self.app.world_mut().resource_mut::<ColoredLightVolume>();
        let (min, size) = volume.window_cells().expect("placed volume");
        let (min, max) = (min / 32, (min + size) / 32);
        for y in min.y..max.y {
            for z in min.z..max.z {
                for x in min.x..max.x {
                    let chunk = IVec3::new(x, y, z);
                    volume.write_chunk(chunk, sources.chunk(chunk));
                }
            }
        }
    }

    /// Lets the flood settle over 30 frames, then reads the ground at `points`.
    fn settled(
        &mut self,
        label: &str,
        points: &[Vec3],
    ) -> Vec<(String, Vec<Vec3>)> {
        for _ in 0..30 {
            self.app.update();
        }
        self.ground(label, points)
    }
}

/// Red and blue sources tint the ground next to them with their own colors.
#[test]
#[ignore = "requires a graphics adapter; run with --ignored"]
fn sources_tint_their_walls() {
    let mut scene = Scene::lamps();
    scene.light_volume(Sources::BOTH);
    for (view, colors) in
        scene.settled("red and blue", &[RED_POINT, BLUE_POINT])
    {
        let (red, blue) = (colors[0], colors[1]);
        assert!(red.x > red.z + 0.1, "{view}: red-lit ground {red}");
        assert!(blue.z > blue.x + 0.1, "{view}: blue-lit ground {blue}");
    }
}

/// Twelve blocks from a blue source its light still colors the ground blue, where the warm
/// lamp color would be red-heavy.
#[test]
#[ignore = "requires a graphics adapter; run with --ignored"]
fn colors_reach_twelve_blocks() {
    let mut scene = Scene::lamps();
    scene.light_volume(Sources {
        red: None,
        blue: Some(IVec3::new(-14, 0, 0)),
    });
    let point = Vec3::new(-1.2, 0., 0.6);
    for (view, colors) in scene.settled("far blue", &[point]) {
        assert!(
            colors[0].z > colors[0].x + 0.05,
            "{view}: ground {}",
            colors[0]
        );
    }
}

/// Without a volume, compiling colored light in leaves the warm lamp light exactly as with
/// it compiled out.
#[test]
#[ignore = "requires a graphics adapter; run with --ignored"]
fn colored_light_off_matches_warm_light() {
    let mut scene = Scene::lamps();
    let on = scene.frames("compiled in, no volume");
    scene.compile(|features| features.colored_light = false);
    let off = scene.frames("compiled out");
    for ((view, on), (_, off)) in on.iter().zip(&off) {
        let worst = on
            .iter()
            .zip(off)
            .map(|(a, b)| (*a - *b).abs().max_element())
            .fold(0., f32::max);
        assert!(worst < 1e-3, "{view}: pixels differ by up to {worst}");
    }
}

/// Moving the window by a chunk keeps the colors where the sources stay inside it.
#[test]
#[ignore = "requires a graphics adapter; run with --ignored"]
fn colors_survive_recentering() {
    let mut scene = Scene::lamps();
    scene.light_volume(Sources::BOTH);
    let before = scene.settled("before", &[RED_POINT, BLUE_POINT]);
    {
        let mut volume =
            scene.app.world_mut().resource_mut::<ColoredLightVolume>();
        for chunk in volume.recenter(Vec3::new(20., 6., 0.)) {
            volume.write_chunk(chunk, Sources::BOTH.chunk(chunk));
        }
    }
    let after = scene.settled("after", &[RED_POINT, BLUE_POINT]);
    for ((view, before), (_, after)) in before.iter().zip(&after) {
        for (b, a) in before.iter().zip(after) {
            assert!(a.abs_diff_eq(*b, 0.02), "{view}: {b} before, {a} after");
        }
    }
}

/// Taking a source away returns its ground to the warm lamp color.
#[test]
#[ignore = "requires a graphics adapter; run with --ignored"]
fn removing_a_source_fades_its_color() {
    let mut scene = Scene::lamps();
    scene.light_volume(Sources::BOTH);
    scene.settled("both", &[BLUE_POINT]);
    scene.relight_volume(Sources {
        red: None,
        blue: None,
    });
    // Light that lost its source fades by at most 6 / 6.42 a step, so it takes about a
    // second, 60 frames of two steps, to fall below the faintest color.
    for _ in 0..60 {
        scene.app.update();
    }
    for (view, colors) in scene.settled("none", &[BLUE_POINT]) {
        let ground = colors[0];
        assert!(
            ground.x > ground.z + 0.1,
            "{view}: ground {ground} is not warm"
        );
    }
}

/// Switching the volume on near, then far, then off never fails, and ends as it started.
#[test]
#[ignore = "requires a graphics adapter; run with --ignored"]
fn colored_light_follows_the_option() {
    let mut scene = Scene::lamps();
    let start = scene.frames("off");
    scene.light_volume(Sources::BOTH);
    scene.settled("near", &[RED_POINT]);
    {
        let world = scene.app.world_mut();
        let codes = world.resource::<ColoredLightVolume>().codes().clone();
        let mut volume = ColoredLightVolume::builder()
            .extent(UVec3::new(256, 128, 256))
            .codes(codes)
            .build();
        for chunk in volume.recenter(super::optics::ABOVE) {
            volume.write_chunk(chunk, Sources::BOTH.chunk(chunk));
        }
        world.insert_resource(volume);
    }
    scene.settled("far", &[RED_POINT]);
    scene
        .app
        .world_mut()
        .remove_resource::<ColoredLightVolume>();
    for _ in 0..5 {
        scene.app.update();
    }
    let end = scene.frames("off again");
    for ((view, start), (_, end)) in start.iter().zip(&end) {
        let worst = start
            .iter()
            .zip(end)
            .map(|(a, b)| (*a - *b).abs().max_element())
            .fold(0., f32::max);
        assert!(worst < 1e-3, "{view}: pixels differ by up to {worst}");
    }
}

/// A fixed lamp retains its diffuse flood behind an occluder, but loses its
/// direct beam. A source edit must move or release the same shadow cubemap.
#[test]
#[ignore = "requires a graphics adapter; run with --ignored"]
fn stationary_lamp_shadows_follow_the_resident_volume() {
    let mut scene = Scene::lamps();
    scene.local_shadows(voxel_render::ColoredLight::Near);
    let lamp = |x| Sources {
        red: Some(IVec3::new(x, 2, -2)),
        blue: None,
    };
    scene.light_volume(lamp(1));
    let open = scene.settled("resident lamp", &[RED_POINT]);
    // Only the shadow caster changes. The flood occupancy stays identical.
    scene.spawn_unlit(
        Color::BLACK,
        Vec3::new(0.2, 3., 4.),
        Vec3::new(0., 1.5, RED_POINT.z),
    );
    let hidden = scene.settled("resident lamp behind wall", &[RED_POINT]);
    scene.relight_volume(lamp(-2));
    let moved = scene.settled("resident lamp on near side", &[RED_POINT]);
    for (((view, before), (_, after)), (_, near)) in
        open.iter().zip(hidden).zip(moved)
    {
        let (clear, shaded, local) = (before[0].x, after[0].x, near[0].x);
        assert!(
            clear > 0.1
                && shaded > 0.01
                && shaded < clear * 0.76
                && local > clear,
            "{view}: direct {clear}, indirect {shaded}, moved {local}"
        );
    }
    let count = |app: &mut App| {
        let world = app.world_mut();
        world.query::<&PointLight>().iter(world).count()
    };
    assert_eq!(count(&mut scene.app), 1);
    scene.relight_volume(Sources {
        red: None,
        blue: None,
    });
    scene.app.update();
    assert_eq!(count(&mut scene.app), 0);
}
