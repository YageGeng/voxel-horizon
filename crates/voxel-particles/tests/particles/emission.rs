//! Emission regressions that exercise stalled uploads and intermittent GPU bursts.
use bevy::prelude::*;
use bevy::render::render_asset::RenderAssetBytesPerFrame;
use bevy_hanabi::{EffectMesh, ParticleEffect};
use voxel_particles::{Debris, MiningDebris};
use voxel_world::StreamingConfig;

use super::{FRAME, Scene};

/// A paused upload cannot consume a one-shot before its mesh and textures reach the GPU.
#[test]
#[ignore = "requires a graphics adapter with compute and render readback"]
fn first_burst_waits_for_upload_and_reuses_its_gpu_instance() {
    let mut scene = Scene::new(true);
    scene
        .app
        .world_mut()
        .resource_mut::<StreamingConfig>()
        .max_in_flight = 4;
    let point = Vec3::new(16.5, 16.56, 16.5);
    scene.look(point.truncate(), 0.45);
    let event = MiningDebris::Chips {
        state: scene.state("stone"),
        point,
        away: Vec3::Y,
    };
    scene.app.insert_resource(RenderAssetBytesPerFrame::new(0));
    scene.emit(event);
    // Hold the request longer than the longest flake lifetime. Its GPU clock has not started.
    scene.frames(36, FRAME);
    let world = scene.app.world_mut();
    let first = world
        .query_filtered::<Entity, With<Debris>>()
        .single(world)
        .expect("the pending action");
    assert!(
        world.get::<ParticleEffect>(first).is_none(),
        "an unuploaded action reached the native spawner"
    );
    scene
        .app
        .insert_resource(RenderAssetBytesPerFrame::default());
    scene.wait_image("the original action after uploads resume", |s| {
        !s.pixels.is_empty()
    });
    let seed = scene
        .app
        .world()
        .get::<ParticleEffect>(first)
        .and_then(|effect| effect.prng_seed)
        .expect("a distinct per-action seed");
    let first_mesh = scene
        .app
        .world()
        .get::<EffectMesh>(first)
        .expect("first particle mesh")
        .0
        .id();
    scene.frames(40, FRAME);
    assert!(scene.capture().pixels.is_empty());
    assert_eq!(scene.emitters(), 0);
    assert!(
        scene.app.world().get::<ParticleEffect>(first).is_some(),
        "the idle interval should reuse the GPU slab"
    );

    scene.look(point.truncate(), 1.0);
    for (offset, material) in [(-0.2, "stone_slab"), (0.2, "stone")] {
        scene.emit(MiningDebris::Chips {
            state: scene.state(material),
            point: point + Vec3::X * offset,
            away: Vec3::Y,
        });
    }
    scene.wait_image("two distinct uploads after idle", |s| {
        s.pixels.iter().any(|(p, _)| p.x < point.x - 0.1)
            && s.pixels.iter().any(|(p, _)| p.x > point.x + 0.1)
    });
    let world = scene.app.world_mut();
    let seeds = world
        .query_filtered::<&ParticleEffect, With<Debris>>()
        .iter(world)
        .map(|effect| effect.prng_seed.expect("a per-action seed"))
        .collect::<std::collections::HashSet<_>>();
    assert_eq!(
        seeds.len(),
        2,
        "concurrent actions must not repeat their scatter"
    );
    assert!(
        !seeds.contains(&seed),
        "a reused emitter inherited its old action's seed"
    );
    assert!(
        world.get::<Debris>(first).is_some(),
        "the first emitter should be reused"
    );
    assert_ne!(
        world
            .get::<EffectMesh>(first)
            .expect("the reused flake's mesh")
            .0
            .id(),
        first_mesh,
        "the reused instance must bind the newly struck model"
    );
    scene.frames(40, FRAME);
    assert_eq!(scene.emitters(), 0);
    let world = scene.app.world_mut();
    assert_eq!(
        world.query::<&ParticleEffect>().iter(world).count(),
        1,
        "only one empty instance of an effect is needed"
    );
    // Only the idle timeout remains, so advance the fixed clock without rendering 180 quiet frames.
    scene.frames(16, std::time::Duration::from_millis(240));
    let world = scene.app.world_mut();
    assert_eq!(
        world.query::<&ParticleEffect>().iter(world).count(),
        0,
        "an unused GPU allocation must retire"
    );
}
