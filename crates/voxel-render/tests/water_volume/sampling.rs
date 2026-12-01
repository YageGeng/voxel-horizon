//! Hardware readbacks and lifecycle regressions for adaptive four-sample water.
use bevy::prelude::*;
use bevy::render::{
    RenderApp,
    render_resource::{CachedPipelineState, PipelineCache, PipelineDescriptor},
    sync_world::RenderEntity,
};
use voxel_block::Aabb;
use voxel_render::{
    CameraEnvironment, VoxelMaterial, WaterPixelEstimates, WaterRegion,
};

use super::{Scene, View};

/// All four mirrored corners leave three rays in shallow water and one in deeper water.
#[test]
#[ignore = "requires a graphics adapter; run with --ignored"]
fn diagonal_water_corners_preserve_quarter_pixel_coverage() {
    let mut scene = Scene::new(
        &[
            View::Orthographic(Msaa::Sample4, 0.1),
            View::Perspective(Msaa::Sample4, 0.1),
        ],
        UVec2::splat(View::SIZE),
    );
    let [near, far] = scene.regions;
    let world = scene.app.world_mut();
    let panes: Vec<_> = world
        .query_filtered::<Entity, With<MeshMaterial3d<VoxelMaterial>>>()
        .iter(world)
        .collect();
    for pane in panes {
        world.despawn(pane);
    }
    world.entity_mut(near).insert(Scene::water(1., -0.125));
    for (x, y) in [(1, 1), (-1, 1), (-1, -1), (1, -1)] {
        let a = Vec3::new(0.001 * x as f32, 0.001 * y as f32, -1.);
        let b = Vec3::new(10. * x as f32, 10. * y as f32, -7.);
        scene
            .app
            .world_mut()
            .entity_mut(far)
            .insert(WaterRegion::from(vec![Aabb {
                min: a.min(b),
                max: a.max(b),
            }]));
        scene.readback("diagonal water corner", |view,image| {
            let c = View::CENTER;
            let pixel = |x,y| image.get_color_at(x,y).expect("corner pixel").to_linear().to_vec3();
            let shallow = pixel(c.wrapping_add_signed(-x), c.wrapping_add_signed(y));
            let deep = pixel(c.wrapping_add_signed(x), c.wrapping_add_signed(-y));
            assert!(deep.distance(shallow) > 0.25);
            let center = pixel(c,c);
            assert!(center.abs_diff_eq(shallow.lerp(deep,0.25),0.012),
                "{view:?} corner ({x},{y}): {center}, shallow {shallow}, deep {deep}");
        });
    }
}

/// The estimate shader is ready on land while the full-resolution image still costs no memory.
#[test]
#[ignore = "requires a graphics adapter; run with --ignored"]
fn four_sample_pipeline_is_warm_before_entering_water() {
    let mut scene = Scene::new(
        &[View::Perspective(Msaa::Sample4, 0.1)],
        UVec2::splat(View::SIZE),
    );
    scene.submerge(false);
    scene.readback("dry pipeline warm-up", |_, _| {});
    let render = scene.app.sub_app(RenderApp).world();
    let cache = render.resource::<PipelineCache>();
    assert!(
        cache.pipelines().any(|p| {
            let PipelineDescriptor::RenderPipelineDescriptor(descriptor) =
                &p.descriptor
            else {
                return false;
            };
            descriptor
                .fragment
                .as_ref()
                .and_then(|f| f.entry_point.as_deref())
                == Some("estimate")
                && matches!(p.state, CachedPipelineState::Ok(_))
        }),
        "estimate pipeline was not prepared on land"
    );
    let camera = scene
        .app
        .world()
        .get::<RenderEntity>(scene.views[0].1)
        .expect("render camera");
    assert!(render.get::<WaterPixelEstimates>(camera.id()).is_none());
}

/// Losing the extracted camera or its water environment releases its render-world image.
#[test]
#[ignore = "requires a graphics adapter; run with --ignored"]
fn camera_lifecycle_releases_and_recreates_estimates() {
    let mut scene = Scene::new(
        &[View::Perspective(Msaa::Sample4, 0.1)],
        UVec2::splat(View::SIZE),
    );
    scene.readback("submerged camera", |_, _| {});
    let camera = scene.views[0].1;
    let render_entity = scene
        .app
        .world()
        .get::<RenderEntity>(camera)
        .expect("render camera")
        .id();
    let allocated = |scene: &Scene| {
        scene
            .app
            .sub_app(RenderApp)
            .world()
            .get::<WaterPixelEstimates>(render_entity)
            .is_some()
    };
    assert!(allocated(&scene));
    scene
        .app
        .world_mut()
        .get_mut::<Camera>(camera)
        .expect("camera")
        .is_active = false;
    scene.app.update();
    assert!(
        !allocated(&scene),
        "inactive camera retains water estimates"
    );
    scene
        .app
        .world_mut()
        .get_mut::<Camera>(camera)
        .expect("camera")
        .is_active = true;
    scene.readback("reactivated camera", |_, _| {});
    assert!(allocated(&scene));
    scene
        .app
        .world_mut()
        .entity_mut(camera)
        .remove::<CameraEnvironment>();
    scene.app.update();
    assert!(
        !allocated(&scene),
        "removed environment retains water estimates"
    );
}
