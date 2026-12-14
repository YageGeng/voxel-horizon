//! A real mesh caster crosses the sunlight reaching the same live stone fragments.
use bevy::{
    camera::visibility::RenderLayers, light::NotShadowCaster, prelude::*,
};
use voxel_core::DayTime;
use voxel_particles::MiningDebris;
use voxel_render::DayTimeVisuals;
use voxel_world::StreamingConfig;

use super::{HOLD, Scene};

/// A caster outside the camera's view darkens open-sky stone, and removing the shadow restores it.
#[test]
#[ignore = "requires native GPU shadow cascades and framebuffer readback"]
fn stone_fragments_receive_the_scene_sun_shadow() {
    let mut scene = Scene::new(true);
    scene
        .app
        .world_mut()
        .resource_mut::<StreamingConfig>()
        .max_in_flight = 4;
    let day = DayTime {
        // Keep the caster off screen in the 14:30 sun.
        ticks: 29 * DayTime::HOUR / 2,
        advance: false,
    };
    let sun = day.sky_rotation() * Vec3::Y;
    let center = Vec3::new(16.5, 22.5, 16.5);
    scene.look_down(center, 2.);
    let world = scene.app.world_mut();
    world.insert_resource(day);
    let mesh = world
        .resource_mut::<Assets<Mesh>>()
        .add(Cuboid::from_size(Vec3::splat(2.5)));
    let material = world
        .resource_mut::<Assets<StandardMaterial>>()
        .add(StandardMaterial::default());
    let caster = world
        .spawn((
            Mesh3d(mesh),
            MeshMaterial3d(material),
            Transform::from_translation(center + sun * 8.),
            NotShadowCaster,
        ))
        .id();
    scene.frames(3, HOLD);
    // Only this elevated cube casts a shadow; the fixture keeps its ground and roof off the camera.
    scene
        .app
        .world_mut()
        .entity_mut(caster)
        .insert(RenderLayers::layer(0));
    scene.emit(MiningDebris::Break {
        state: scene.state("stone"),
        cell: center.floor().as_ivec3(),
    });
    let lit = scene.wait_image("sunlit stone", |image| image.pixels.len() > 80);
    scene
        .app
        .world_mut()
        .entity_mut(caster)
        .remove::<NotShadowCaster>();
    scene.frames(10, HOLD);
    let shadow = scene.capture();
    scene
        .app
        .world_mut()
        .entity_mut(caster)
        .insert(NotShadowCaster);
    scene.frames(10, HOLD);
    let restored = scene.capture();
    let (daylight, shaded, recovered) =
        (lit.mean_light(), shadow.mean_light(), restored.mean_light());
    eprintln!(
        "Projected shadow on living stone: {daylight:.5}, {shaded:.5}, {recovered:.5}"
    );
    assert!(
        shaded > 0.03
            && shaded + 0.04 < daylight
            && (daylight - recovered).abs() < 0.015,
        "sunlit, shadowed and restored stone: {daylight}, {shaded}, {recovered}"
    );
}
