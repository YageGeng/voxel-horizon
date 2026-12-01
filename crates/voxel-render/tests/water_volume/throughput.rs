//! GPU timestamp comparison for long rays with identical geometry and different illumination.

use std::time::{Duration, Instant};

use bevy::{diagnostic::DiagnosticsStore, prelude::*};
use voxel_block::Aabb;
use voxel_mesh::{LightLevels, WaterVolume};
use voxel_render::WaterRegion;

use super::{Scene, View};

/// Measures only the opaque water pass. Run alone on an idle GPU for comparable timings.
#[test]
#[ignore = "requires a GPU with render-pass timestamps; run with --ignored --nocapture"]
fn underwater_interval_throughput() {
    let mut scene =
        Scene::new(&[View::Orthographic(Msaa::Off, 0.)], UVec2::new(640, 360));
    let [region, other] = scene.regions;
    let world = scene.app.world_mut();
    world.entity_mut(other).remove::<WaterRegion>();
    // Every pixel must traverse every slab before hitting the wall.
    for mut wall in world.query_filtered::<&mut Transform, With<MeshMaterial3d<StandardMaterial>>>().iter_mut(world) {
        wall.translation.z = -100.5;
    }
    for count in [8, 32, 64] {
        for mixed in [false, true] {
            let slabs: Vec<_> = (0..count)
                .map(|i| WaterVolume {
                    bounds: Aabb {
                        min: Vec3::new(-2., -2., -(i as f32) - 1.),
                        max: Vec3::new(2., 2., -(i as f32)),
                    },
                    light: LightLevels::new(
                        8,
                        if mixed && i % 2 == 0 { 12 } else { 13 },
                    ),
                })
                .collect();
            scene
                .app
                .world_mut()
                .entity_mut(region)
                .insert(WaterRegion::from(slabs));
            let mut previous = None;
            let mut samples = Vec::with_capacity(30);
            let deadline = Instant::now() + Duration::from_secs(40);
            while samples.len() < 30 {
                assert!(
                    Instant::now() < deadline,
                    "missing GPU timestamps for {count} slabs"
                );
                scene.app.update();
                let measurement = scene
                    .app
                    .world()
                    .resource::<DiagnosticsStore>()
                    .iter()
                    .find(|d| {
                        d.path()
                            .as_str()
                            .ends_with("underwater_attenuation/elapsed_gpu")
                    })
                    .and_then(|d| d.measurement());
                if let Some(m) = measurement
                    && previous != Some(m.time)
                {
                    samples.push(m.value);
                    previous = Some(m.time);
                }
            }
            // Drop ten warm-up readbacks; the percentile uses the nearest rank of twenty samples.
            let timed = &mut samples[10..];
            timed.sort_by(f64::total_cmp);
            println!(
                "{count} slabs, mixed={mixed}, median={:.3} ms, P95={:.3} ms",
                (timed[9] + timed[10]) * 0.5,
                timed[18]
            );
        }
    }
}
