//! Light shafts: sunlight through a gap lights the fog in its beam and nowhere else.

use voxel_core::DayTime;
use voxel_render::{HeightLayer, LightShafts};

use super::*;

/// Pixel row of the center column that looks at the plate's shadow, three blocks above the
/// hole at the beam's depth.
const SHADOW_ROW: u32 = 11;

/// A dry single-sample view and a dry multisampled one facing a beam: the sun shines along
/// -X through a 2-block hole in a plate at x = 3 that otherwise shadows every sight line,
/// in front of a grey backdrop at z = -20, through dense haze, at the first sunrise. The
/// backdrop catches a pass that overwrites the scene instead of adding to it.
fn beam_scene() -> Scene {
    let mut scene = Scene::new(
        &[View::Dry, View::Perspective(Msaa::Sample4, 0.1)],
        UVec2::splat(View::SIZE),
    );
    scene.submerge(false);
    scene.clear_fixture();
    let world = scene.app.world_mut();
    // The shafts' strength follows the sun's height in the sky.
    world.insert_resource(DayTime {
        ticks: DayTime::DAY / 4,
        advance: false,
    });
    let black = world.resource_mut::<Assets<StandardMaterial>>().add(
        StandardMaterial {
            base_color: Color::BLACK,
            unlit: true,
            ..default()
        },
    );
    let grey = world.resource_mut::<Assets<StandardMaterial>>().add(
        StandardMaterial {
            base_color: Color::linear_rgb(0.2, 0.2, 0.2),
            unlit: true,
            ..default()
        },
    );
    // The plate around a hole centered at (3, 0, -10), and the backdrop.
    for (size, center, material) in [
        (Vec3::new(0.5, 9., 35.), Vec3::new(3., 5.5, -12.5), &black),
        (Vec3::new(0.5, 9., 35.), Vec3::new(3., -5.5, -12.5), &black),
        (Vec3::new(0.5, 2., 14.), Vec3::new(3., 0., -2.), &black),
        (Vec3::new(0.5, 2., 19.), Vec3::new(3., 0., -20.5), &black),
        (Vec3::new(60., 60., 0.5), Vec3::new(0., 0., -20.), &grey),
    ] {
        let mesh = world
            .resource_mut::<Assets<Mesh>>()
            .add(Cuboid::from_size(size));
        world.spawn((
            Mesh3d(mesh),
            MeshMaterial3d(material.clone()),
            Transform::from_translation(center),
        ));
    }
    scene.aim_sun(-Vec3::X, Vec3::Y);
    scene.write_fog(
        TerrainFog::builder()
            .haze(HeightLayer {
                density: 0.05,
                floor: 100.,
                height: 48.,
            })
            .build(),
    );
    scene
}

/// Gives every view light shafts of `steps`, or takes them away.
fn shafts(scene: &mut Scene, steps: Option<u32>) {
    let cameras: Vec<_> =
        scene.views.iter().map(|(_, camera, _)| *camera).collect();
    for camera in cameras {
        let mut entity = scene.app.world_mut().entity_mut(camera);
        match steps {
            Some(steps) => entity.insert(LightShafts { steps }),
            None => entity.remove::<LightShafts>(),
        };
    }
}

/// Linear RGB of the beam pixel and the shadowed pixel in each view, in view order.
fn sample(scene: &mut Scene, label: &str) -> Vec<(String, Vec3, Vec3)> {
    let mut pixels = Vec::new();
    scene.readback(label, |view, image| {
        let at = |y| {
            image
                .get_color_at(View::CENTER, y)
                .expect("sample pixel")
                .to_linear()
                .to_vec3()
        };
        pixels.push((format!("{view:?}"), at(View::CENTER), at(SHADOW_ROW)));
    });
    pixels.sort_by(|a, b| a.0.cmp(&b.0));
    pixels
}

/// Sunlight through a hole in a plate lights the fog in its beam and nowhere else, in single
/// and multisampled views; with no LightShafts component the frame matches the baseline.
#[test]
#[ignore = "requires a graphics adapter; run with --ignored"]
fn shafts_light_only_the_beam() {
    let mut scene = beam_scene();
    let baseline = sample(&mut scene, "no shafts");
    shafts(&mut scene, Some(16));
    let lit = sample(&mut scene, "shafts");
    for ((view, beam, shadow), (_, base_beam, base_shadow)) in
        lit.iter().zip(&baseline)
    {
        assert!(
            beam.element_sum() > base_beam.element_sum() + 0.015,
            "{view}: beam {beam}, baseline {base_beam}"
        );
        assert!(
            shadow.abs_diff_eq(*base_shadow, 0.005),
            "{view}: shadow {shadow}, baseline {base_shadow}"
        );
    }
    shafts(&mut scene, None);
    let off = sample(&mut scene, "shafts removed");
    for ((view, beam, shadow), (_, base_beam, base_shadow)) in
        off.iter().zip(&baseline)
    {
        assert!(
            beam.abs_diff_eq(*base_beam, 1e-6),
            "{view}: {beam} vs {base_beam}"
        );
        assert!(shadow.abs_diff_eq(*base_shadow, 1e-6), "{view}");
    }
}

/// Light the shafts add to an underwater view whose water surface lies `depth` blocks above
/// the eye, averaged over the frame. The sun stands overhead, so its path meets the rippled
/// surface straight above each point and every depth sees the same beam pattern.
fn underwater_beam(depth: f32, look: Vec3) -> Vec3 {
    let mut scene = Scene::new(
        &[View::Perspective(Msaa::Off, 0.1)],
        UVec2::splat(View::SIZE),
    );
    scene.aim_sun(-Vec3::Y, Vec3::Z);
    let camera = scene.views.first().expect("underwater camera").1;
    let world = scene.app.world_mut();
    world
        .get_mut::<CameraEnvironment>(camera)
        .expect("camera environment")
        .water_surface = depth;
    // Up needs another reference axis than Y.
    let up = if look.y.abs() > 0.9 { Vec3::Z } else { Vec3::Y };
    world
        .entity_mut(camera)
        .insert(Transform::default().looking_to(look, up));
    let mean = |scene: &mut Scene, label: &str| {
        let mut color = Vec3::ZERO;
        scene.readback(label, |_, image| {
            for y in 0..View::SIZE {
                for x in 0..View::SIZE {
                    color += image
                        .get_color_at(x, y)
                        .expect("frame pixel")
                        .to_linear()
                        .to_vec3();
                }
            }
            color /= (View::SIZE * View::SIZE) as f32;
        });
        color
    };
    let without = mean(&mut scene, "underwater, no shafts");
    shafts(&mut scene, Some(16));
    let with = mean(&mut scene, "underwater shafts");
    with - without
}

/// Under water the shafts add light that fades as the surface lies deeper above the eye.
#[test]
#[ignore = "requires a graphics adapter; run with --ignored"]
fn underwater_beams_fade_with_depth() {
    let shallow = underwater_beam(2.0, -Vec3::Z);
    let deep = underwater_beam(12.0, -Vec3::Z);
    assert!(shallow.element_sum() > 0.01, "shallow {shallow}");
    assert!(
        shallow.element_sum() > 1.5 * deep.element_sum(),
        "shallow {shallow}, deep {deep}"
    );
}

/// Looking up from under water, the march stops at the surface: a surface one block up
/// scatters less than water reaching thirty blocks up, not the air above it as lit water.
#[test]
#[ignore = "requires a graphics adapter; run with --ignored"]
fn underwater_beams_stop_at_the_surface() {
    let near = underwater_beam(1.0, Vec3::Y);
    let far = underwater_beam(30.0, Vec3::Y);
    assert!(
        near.element_sum() < far.element_sum(),
        "surface 1 up {near}, 30 up {far}"
    );
}
