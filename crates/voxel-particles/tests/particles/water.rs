//! Distance-dependent water transmission on both sides of the main transparent pass.
use super::{FRAME, HOLD, Scene};
use bevy::prelude::*;
use voxel_block::Aabb;
use voxel_core::DayTime;
use voxel_mesh::{LightLevels, WaterVolume};
use voxel_particles::MiningDebris;
use voxel_render::{CameraEnvironment, WaterRegion};
use voxel_world::StreamingConfig;

/// Measures the same glass and stone bursts through six blocks of dark water and with the water behind them.
#[test]
#[ignore = "requires a graphics adapter with compute and render readback"]
fn submerged_glass_and_stone_follow_the_same_optical_path() {
    let mut scene = Scene::new(true);
    scene.look(Vec2::new(16.5, 22.5), 4.0);
    scene.background(Color::BLACK);
    let world = scene.app.world_mut();
    world.resource_mut::<StreamingConfig>().max_in_flight = 4;
    world.insert_resource(DayTime {
        ticks: DayTime::DAY / 2,
        advance: false,
    });
    let camera = world
        .query_filtered::<Entity, With<Camera3d>>()
        .single(world)
        .unwrap();
    world
        .entity_mut(camera)
        .insert(CameraEnvironment::default());
    // The camera is on the near boundary of this source cell; the water behind its eye adds no path length.
    scene.set(IVec3::new(16, 22, 25), scene.state("water"));
    for (x, material) in [(15, "stone"), (17, "glass")] {
        scene.emit(MiningDebris::Break {
            state: scene.state(material),
            cell: IVec3::new(x, 22, 16),
        });
    }
    scene.wait_image("submerged stone and glass are visible", |sample| {
        let mut counts = [0; 2];
        for (p, _) in &sample.pixels {
            counts[usize::from(p.x > 16.5)] += 1;
        }
        counts.into_iter().all(|n| n > 40)
    });
    assert!(
        scene
            .app
            .world()
            .get::<CameraEnvironment>(camera)
            .unwrap()
            .underwater
    );

    // All the synthetic water is unlit. Each foreground color is multiplied by exp(-0.075 * wet distance).
    // A black background stays black, so its partial coverage through the glass cancels in the ratio.
    let region = |near: f32| {
        WaterRegion::from(vec![WaterVolume {
            bounds: Aabb {
                min: Vec3::new(13., 20., near - 6.),
                max: Vec3::new(20., 25., near),
            },
            light: LightLevels::new(0, 0),
        }])
    };
    // Let the four depth slices spread apart on screen before freezing the comparison.
    scene.frames(8, FRAME);
    let slab = scene.app.world_mut().spawn(region(15.)).id();
    let mut energy = [[0_f32; 2]; 2];
    for (samples, near) in energy.iter_mut().zip([15., 24.]) {
        scene.app.world_mut().entity_mut(slab).insert(region(near));
        scene.frames(6, HOLD);
        for (p, rgb) in &scene.capture().pixels {
            let linear = LinearRgba::from(Srgba::rgb(rgb.x, rgb.y, rgb.z));
            samples[usize::from(p.x > 16.5)] +=
                linear.red + linear.green + linear.blue;
        }
    }
    let expected = (-0.075_f32 * 6.).exp();
    for (i, material) in ["stone", "glass"].iter().enumerate() {
        let ratio = energy[1][i] / energy[0][i];
        eprintln!(
            "{material} transmission through six blocks of water: {ratio:.4} (expected {expected:.4})"
        );
        assert!(
            (ratio - expected).abs() < 0.06,
            "{material} transmitted {ratio}, expected {expected}, energies {energy:?}"
        );
    }
}
