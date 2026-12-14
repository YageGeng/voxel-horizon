//! Real GPU regressions for the production Hanabi mining effects.

mod daylight;
mod emission;
mod scene;
mod shadows;
mod terrain;
mod water;

use bevy::prelude::*;
use scene::Scene;
use std::time::{Duration, Instant};
use voxel_assets::Blocks;
use voxel_block::{BlockId, Face};
use voxel_core::GameState;
use voxel_particles::MiningDebris;
use voxel_scene::LightFrom;
use voxel_world::StreamingConfig;

const FRAME: Duration = Duration::from_nanos(16_666_667);
const HOLD: Duration = Duration::from_micros(1);

/// Exercises cold bursts, actual silhouettes, expiry, collision and live edits on native GPU particles.
#[test]
#[ignore = "requires a graphics adapter with compute and render readback"]
fn native_fragments_follow_voxel_terrain() {
    let mut scene = Scene::new(true);
    let slab = scene.state("stone_slab");
    let stone = scene.state("stone");
    let slab = scene
        .app
        .world()
        .resource::<Blocks>()
        .0
        .with_property(slab, "half", "top")
        .unwrap();
    let cell = IVec3::splat(16);
    scene.emit(MiningDebris::Break { state: slab, cell });
    scene.frames(8, HOLD);
    assert_eq!(
        scene.emitters(),
        1,
        "one native effect should own the 64 pieces"
    );
    assert!(
        scene.capture().pixels.is_empty(),
        "a fragment appeared before the first terrain light field"
    );

    scene
        .app
        .world_mut()
        .resource_mut::<StreamingConfig>()
        .max_in_flight = 4;
    let first =
        scene.wait_image("initial top slab", |image| image.pixels.len() > 40);
    let (bottom, top) = first.y_extent();
    assert!(
        bottom > 16.50 && top < 17.04 && top - bottom > 0.27,
        "burst did not follow the upper half-slab model: {bottom}..{top}"
    );
    scene.look(Vec2::new(16.5, 16.6), 4.);
    scene.emit(MiningDebris::Hit {
        state: stone,
        point: Vec3::new(15.1, 16.6, 16.),
        face: Face::Up,
    });
    scene.emit(MiningDebris::Chips {
        state: stone,
        point: Vec3::new(17.8, 16.6, 16.),
        away: Vec3::Y,
    });
    scene.wait_image("simultaneous hit and rock effects", |image| {
        image.pixels.iter().any(|(p, _)| p.x < 15.4)
            && image.pixels.iter().any(|(p, _)| p.x > 17.6)
    });
    assert_eq!(
        scene.emitters(),
        3,
        "the new bursts must not replace the old one"
    );
    scene.frames(90, FRAME);
    assert!(
        scene.capture().pixels.is_empty(),
        "expired fragments still rendered"
    );

    // A flake starts above the next voxel, where the fence's collision post protrudes by half a block.
    let post = Vec3::new(16.5, 16.56, 16.5);
    scene.look(post.truncate(), 0.45);
    scene.emit(MiningDebris::Chips {
        state: stone,
        point: post,
        away: Vec3::Y,
    });
    scene.wait_image("chipping flakes before impact", |image| {
        !image.pixels.is_empty()
    });
    scene.frames(13, FRAME);
    let landed = scene.capture();
    let (bottom, top) = landed.y_extent();
    assert!(
        !landed.pixels.is_empty() && bottom >= 16.495 && top <= 16.52,
        "flakes did not land on the extended collision box: {bottom}..{top}"
    );
    let light_cell = IVec3::new(17, 16, 16);
    scene.set(light_cell, scene.state("lamp"));
    let dark = landed.mean_light();
    let lit = scene
        .wait_image("lamp lit the same stationary flakes", |image| {
            !image.pixels.is_empty() && image.mean_light() > dark + 0.05
        });
    scene.set(light_cell, BlockId::AIR);
    scene.wait_image("lamp removal reached the same flakes", |image| {
        !image.pixels.is_empty() && image.mean_light() + 0.04 < lit.mean_light()
    });

    // Both chips cross the same voxel boundary towards a stationary lamp. Their light must
    // increase without an edit or a second emission providing a new light value.
    scene.set(light_cell, scene.state("lamp"));
    scene.frames(36, FRAME);
    scene.look(Vec2::new(16., 16.7), 1.2);
    scene.emit(MiningDebris::Hit {
        state: stone,
        point: Vec3::new(15.915, 16.7, 16.5),
        face: Face::East,
    });
    let before = scene
        .wait_image("chips on the far side of the light boundary", |image| {
            !image.pixels.is_empty() && image.mean_light() > 0.03
        });
    assert!(before.pixels.iter().all(|(p, _)| p.x < 16.01));
    scene.frames(10, FRAME);
    let across = scene.capture();
    assert!(
        !across.pixels.is_empty()
            && across.pixels.iter().all(|(p, _)| p.x > 16.0)
    );
    assert!(
        across.mean_light() > before.mean_light() + 0.004,
        "crossing towards the lamp retained the old cell light: {} -> {}",
        before.mean_light(),
        across.mean_light()
    );

    scene
        .app
        .world_mut()
        .resource_mut::<NextState<GameState>>()
        .set(GameState::Title);
    scene.frames(4, HOLD);
    assert_eq!(scene.emitters(), 0);
    assert!(
        scene.capture().pixels.is_empty(),
        "leaving the world retained GPU particles"
    );
    scene.emit(MiningDebris::Chips {
        state: stone,
        point: post,
        away: Vec3::Y,
    });
    scene.frames(2, HOLD);
    scene.enter();
    assert_eq!(
        scene.emitters(),
        0,
        "a request from the title screen leaked into the next world"
    );
    scene.look(post.truncate(), 0.45);
    scene.emit(MiningDebris::Chips {
        state: stone,
        point: post,
        away: Vec3::Y,
    });
    let fresh = scene.wait_image("fresh effect after reentry", |image| {
        !image.pixels.is_empty()
    });
    assert!(
        fresh.mean_light() + 0.04 < lit.mean_light(),
        "old world's lamp survived the atlas reset"
    );

    scene.frames(90, FRAME);
    scene.look(Vec2::new(16., 16.5), 10.);
    scene.set(IVec3::new(20, 16, 16), scene.state("lamp"));
    for x in [12, 19] {
        scene.emit(MiningDebris::Break {
            state: stone,
            cell: IVec3::new(x, 16, 16),
        });
    }
    // The two instances share their mesh and effect asset but cross the x=16 atlas-page boundary.
    scene.wait_image(
        "same-asset bursts sample separate world pages",
        |image| {
            let mut totals = [0., 0.];
            let mut counts = [0u16, 0];
            for (p, color) in &image.pixels {
                let group = usize::from(p.x > 16.);
                totals[group] += color.element_sum() / 3.;
                counts[group] += 1;
            }
            let [left, right] = totals;
            let [left_count, right_count] = counts;
            left_count > 4
                && right_count > 4
                && right / f32::from(right_count)
                    > left / f32::from(left_count) + 0.05
        },
    );
    assert_eq!(scene.emitters(), 2);
}

/// The first chipping action must reach the framebuffer at 60 Hz with Bevy's asynchronous GPU pipelines.
#[test]
#[ignore = "requires a graphics adapter with asynchronous compute pipelines"]
fn first_chipping_hit_survives_cold_async_pipelines() {
    let mut scene = Scene::new(false);
    scene
        .app
        .world_mut()
        .resource_mut::<StreamingConfig>()
        .max_in_flight = 4;
    let post = Vec3::new(16.5, 16.56, 16.5);
    scene.look(post.truncate(), 0.45);
    // A held item requests real chunk illumination without warming any Hanabi effect or pipeline.
    let world = scene.app.world_mut();
    let holder = world.spawn(Transform::from_translation(post)).id();
    let held = world
        .spawn((
            LightFrom(holder),
            Transform::from_translation(post),
            Visibility::Hidden,
        ))
        .id();
    let deadline = Instant::now() + Duration::from_secs(15);
    while scene.app.world().get::<Visibility>(held)
        != Some(&Visibility::Inherited)
    {
        scene.frames(1, FRAME);
        assert!(
            Instant::now() < deadline,
            "the held item never received a light field"
        );
    }
    assert_eq!(scene.emitters(), 0);
    assert!(scene.capture_with_step(FRAME).pixels.is_empty());
    let before = scene.app.world().resource::<Time<Virtual>>().elapsed();
    scene.emit(MiningDebris::Chips {
        state: scene.state("stone"),
        point: post,
        away: Vec3::Y,
    });
    loop {
        let elapsed = scene
            .app
            .world()
            .resource::<Time<Virtual>>()
            .elapsed()
            .checked_sub(before)
            .expect("simulation clock advanced");
        assert!(
            elapsed < Duration::from_millis(500),
            "the first cold chipping hit expired without a visible frame"
        );
        let image = scene.capture_with_step(FRAME);
        if !image.pixels.is_empty() {
            let delivered = scene
                .app
                .world()
                .resource::<Time<Virtual>>()
                .elapsed()
                .checked_sub(before)
                .expect("simulation clock advanced");
            eprintln!(
                "first cold chipping readback requested at {elapsed:?}, delivered at {delivered:?}, {} pixels",
                image.pixels.len()
            );
            image.save("first-chipping");
            break;
        }
    }
}

/// Compares shipped stone, biome-tinted grass and glass under the same daylight.
#[test]
#[ignore = "requires a graphics adapter with compute and render readback"]
fn shipped_particle_surfaces_preserve_color_and_alpha() {
    let mut scene = Scene::new(true);
    // Compare under neutral noon light so dawn does not warm the slate texture.
    scene.app.insert_resource(voxel_core::DayTime {
        ticks: voxel_core::DayTime::DAY / 2,
        advance: false,
    });
    let cell = IVec3::splat(16);
    for z in 14..=18 {
        for x in 14..=18 {
            scene.set(IVec3::new(x, 20, z), BlockId::AIR);
        }
    }
    scene.look_down(cell.as_vec3() + 0.5, 1.9);
    scene
        .app
        .world_mut()
        .resource_mut::<StreamingConfig>()
        .max_in_flight = 4;
    for name in ["stone", "grass", "glass"] {
        let state = scene.state(name);
        let mut verified = false;
        // Some glass samples land on a fully opaque frame. Several bursts also cover the translucent glints.
        for _ in 0..if name == "glass" { 6 } else { 1 } {
            scene.emit(MiningDebris::Break { state, cell });
            scene.wait_image(name, |s| {
                s.pixels.len() > 40 && s.mean_light() > 0.04
            });
            scene.frames(6, FRAME);
            let image = scene.capture();
            assert!(
                image.pixels.len() > 40,
                "{name} did not leave visible geometry"
            );
            match name {
                "stone" => {
                    // The pack's stone uses the blue-grey SHALE ramp. Verify its actual
                    // channel order so a grass or water swatch cannot substitute for it.
                    let slate = image
                        .pixels
                        .iter()
                        .filter(|(_, c)| {
                            c.z > c.y && c.y > c.x && c.z > c.x * 1.1
                        })
                        .count();
                    assert!(
                        slate * 2 > image.pixels.len(),
                        "stone lost its fixed blue-grey tint: {slate}/{}",
                        image.pixels.len()
                    );
                    verified = true;
                },
                "grass" => {
                    let green = image
                        .pixels
                        .iter()
                        .filter(|(_, c)| c.y > c.x * 1.08 && c.y > c.z * 1.2)
                        .count();
                    assert!(
                        green * 2 > image.pixels.len(),
                        "the top of a grass fragment lost its biome tint: {green}/{}",
                        image.pixels.len()
                    );
                    verified = true;
                },
                _ => {
                    scene.background(Color::BLACK);
                    let black = scene.capture();
                    verified = image.blended_with(&black) > 4;
                    scene.background(Color::srgb(1., 0., 1.));
                },
            }
            if verified {
                image.save(name);
            }
            scene.frames(90, FRAME);
            if verified {
                break;
            }
        }
        assert!(
            verified,
            "{name} never showed its expected surface on the GPU"
        );
    }
}

/// Prints synchronized steady frame times and the first visible frame for real production terrain effects.
#[test]
#[ignore = "GPU performance measurement, run separately from other tests"]
fn measure_native_fragments() {
    let begin = Instant::now();
    let mut scene = Scene::new(true);
    scene
        .app
        .world_mut()
        .resource_mut::<StreamingConfig>()
        .max_in_flight = 4;
    let stone = scene.state("stone");
    scene.look(Vec2::new(16., 16.8), 10.);
    eprintln!(
        "particle benchmark pack, GPU and world startup: {:.2} ms",
        begin.elapsed().as_secs_f64() * 1000.
    );
    let mut single_coverage = 0;
    for (label, bursts) in [
        ("empty", 0),
        ("first single", 1),
        ("warm single", 1),
        ("64 simultaneous", 64),
    ] {
        let emit = Instant::now();
        for i in 0..bursts {
            scene.emit(MiningDebris::Break {
                state: stone,
                cell: IVec3::new(12 + i % 8, 16, 12 + i / 8),
            });
        }
        // Several rows project onto one another at this viewpoint, but all eight columns must draw.
        let visible = scene.wait_image(label, |image| match bursts {
            0 => image.pixels.is_empty(),
            1 => !image.pixels.is_empty(),
            _ => image.pixels.len() >= single_coverage * 4,
        });
        assert_eq!(
            scene.emitters(),
            usize::try_from(bursts).expect("nonnegative burst count")
        );
        if bursts == 1 {
            single_coverage = visible.pixels.len();
        }
        let first_ms = emit.elapsed().as_secs_f64() * 1000.;
        let mut sample = Vec::with_capacity(48);
        // 0.4 s at 120 Hz keeps every warmed particle younger than its minimum 0.5 s lifetime.
        for _ in 0..48 {
            let start = Instant::now();
            scene.frames(1, Duration::from_secs_f64(1. / 120.));
            sample.push(start.elapsed().as_secs_f64() * 1000.);
        }
        sample.sort_unstable_by(f64::total_cmp);
        eprintln!(
            "particle benchmark {label}, {bursts} bursts: first verified readback {first_ms:.2} ms, {} pixels, synchronized frame p50 {:.3} ms, p90 {:.3} ms",
            visible.pixels.len(),
            (sample[23] + sample[24]) * 0.5,
            sample[43]
        );
        scene.frames(90, FRAME);
        assert!(
            scene.capture().pixels.is_empty(),
            "benchmark workload leaked across cases"
        );
    }
}
