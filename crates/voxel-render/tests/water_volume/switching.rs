//! Cold format changes must not interrupt rendering of an active world camera.

use super::*;
use bevy::{
    anti_alias::taa::TemporalAntiAliasing,
    camera::Hdr,
    core_pipeline::prepass::NoBackgroundMotionVectors,
    light::ShadowFilteringMethod,
    pbr::{
        MeshPipelineKey, SpecializedMaterialPipelineCache, ViewKeyCache,
        ViewKeyPrepassCache,
    },
    render::{
        camera::ExtractedCamera, sync_world::RenderEntity, view::ExtractedView,
    },
};

impl Scene {
    /// Use the game's asynchronous pipeline cache, without sharing window or GPU state.
    fn live(cameras: &[View]) -> Self {
        Self::with_renderer(
            cameras,
            UVec2::splat(View::SIZE),
            RenderPlugin::default(),
            |_| (Self::fixture_array(), u32::MAX),
        )
    }
}

/// Every live frame must keep the glass, update the background and eventually
/// use the requested sample count and color format, even on the first switch.
#[test]
#[ignore = "requires a graphics adapter for asynchronous pipeline compilation"]
fn switching_msaa_and_hdr_keeps_drawing_live_frames() {
    let mut scene = Scene::live(&[View::Dry]);
    let (_, camera, target) = scene.views[0].clone();
    scene.clear_fixture();
    let world = scene.app.world_mut();
    let eye = Vec3::new(16., 0., 16.);
    world
        .entity_mut(camera)
        .insert(Transform::from_translation(eye));
    // A blue pane on a red wall distinguishes missing glass from a missing scene.
    let materials = world.resource::<VoxelMaterials>();
    let pair = [materials.cutout.clone(), materials.translucent.clone()];
    for (layer, material) in pair.into_iter().enumerate() {
        let quad = packed_rectangle(
            12.,
            12.,
            PackedVertex::builder()
                .layer(layer as u16)
                .paint(UNSHADED)
                .light(light(0))
                .build(),
        );
        let handle = world.resource_mut::<Assets<Mesh>>().add(quad);
        world.spawn((
            Mesh3d(handle),
            MeshMaterial3d(material),
            Transform::from_translation(
                eye - Vec3::Z * (139. - layer as f32 * 8.),
            ),
        ));
    }
    let reference = scene.pixel("warm front glass", View::CENTER, View::CENTER);
    assert!(reference.z > 0.7, "reference {reference}");
    let render_id = scene.app.world().get::<RenderEntity>(camera).unwrap().id();
    // A render-only fallback must not remove and re-add the user's HDR component.
    let (removed, removals) = mpsc::channel();
    scene.app.world_mut().entity_mut(camera).observe(
        move |_: On<'_, '_, Remove<Hdr>>| {
            let _ = removed.send(());
        },
    );
    let baseline_keys = scene
        .app
        .sub_app(RenderApp)
        .world()
        .resource::<ViewKeyPrepassCache>()
        .len();
    let mut defects = Vec::new();
    let mut layout_mismatches = 0;
    for (msaa, hdr) in [
        (Msaa::Sample4, false),
        (Msaa::Sample4, true),
        (Msaa::Off, false),
    ] {
        let mut entity = scene.app.world_mut().entity_mut(camera);
        entity.insert(msaa);
        if hdr {
            entity.insert(Hdr);
        } else {
            entity.remove::<Hdr>();
        }
        let (tx, rx) = mpsc::channel();
        let deadline = Instant::now() + Duration::from_secs(60);
        let mut settled = 0;
        let mut requested = 0;
        let mut received = 0;
        while settled < 3 || received < requested {
            assert!(
                Instant::now() < deadline,
                "switch timed out: {msaa:?} hdr={hdr}"
            );
            if settled < 3 {
                // Alternate the clear color to reject replaying a frozen last frame.
                let green = requested % 2 == 0;
                let world = scene.app.world_mut();
                world.get_mut::<Camera>(camera).unwrap().clear_color =
                    ClearColorConfig::Custom(if green {
                        Color::linear_rgb(0., 1., 0.)
                    } else {
                        Color::BLACK
                    });
                let send = tx.clone();
                world.spawn(Screenshot::image(target.clone())).observe(
                    move |shot: On<'_, '_, ScreenshotCaptured>| {
                        let read = |p| {
                            shot.image
                                .get_color_at(p, p)
                                .unwrap()
                                .to_linear()
                                .to_vec3()
                        };
                        send.send((
                            requested,
                            green,
                            read(0),
                            read(View::CENTER),
                        ))
                        .unwrap();
                    },
                );
                requested += 1;
            }
            scene.app.update();
            let render = scene.app.sub_app(RenderApp).world();
            // Both Bevy specializers must see the displayed layout, even while
            // the pending pipeline is being built for another sample count.
            let view = render.get::<ExtractedView>(render_id).unwrap();
            let key =
                &render.resource::<ViewKeyCache>()[&view.retained_view_entity];
            let depth_key = &render.resource::<ViewKeyPrepassCache>()
                [&view.retained_view_entity];
            let samples = render.get::<Msaa>(render_id).unwrap().samples();
            if key.msaa_samples() != samples
                || depth_key.msaa_samples() != samples
                || key.target_format() != view.target_format
            {
                layout_mismatches += 1;
            }
            let applied = render.get::<Msaa>(render_id) == Some(&msaa)
                && render
                    .get::<ExtractedCamera>(render_id)
                    .is_some_and(|c| c.hdr == hdr)
                && render
                    .resource::<PipelineCache>()
                    .waiting_pipelines()
                    .next()
                    .is_none();
            settled = if applied { settled + 1 } else { 0 };
            for (frame, green, corner, center) in rx.try_iter() {
                received += 1;
                if (corner.y > 0.5) != green
                    || center.z < 0.65
                    || center.x < 0.04
                {
                    defects.push((msaa, hdr, frame, corner, center));
                }
            }
        }
        eprintln!("switch {msaa:?} hdr={hdr}, checked {received} frames");
    }
    // Complete pending compilation before teardown even on a failed frame.
    assert_eq!(
        layout_mismatches, 0,
        "pipelines used the pending view layout"
    );
    assert!(
        defects.is_empty(),
        "{} broken frames, first {:?}",
        defects.len(),
        defects.first()
    );
    assert_eq!(
        removals.try_iter().count(),
        1,
        "unexpected gameplay HDR transitions"
    );

    // A missing shader from another pass must not hold a ready camera hostage.
    let unrelated = scene
        .app
        .sub_app(RenderApp)
        .world()
        .resource::<PipelineCache>()
        .queue_render_pipeline(default());
    // Queue the unrelated shader on the very frame that requests the warmed mode.
    scene
        .app
        .world_mut()
        .entity_mut(camera)
        .insert(Msaa::Sample4);
    for _ in 0..8 {
        scene.app.update();
    }
    let render = scene.app.sub_app(RenderApp).world();
    assert!(
        render
            .resource::<PipelineCache>()
            .waiting_pipelines()
            .any(|id| id == unrelated.id())
    );
    let keys = render.resource::<ViewKeyPrepassCache>().len();
    assert_eq!(
        (render.get::<Msaa>(render_id), keys),
        (Some(&Msaa::Sample4), baseline_keys),
        "finished switches must release all preview keys even with unrelated pending work"
    );
}

/// Exercise the sky reflection map and motion prepass of a game camera. TAA
/// must start fresh on the first frame actually presented, not on its preview.
#[test]
#[ignore = "requires a graphics adapter for camera changes with the sky enabled"]
fn temporal_handoff_keeps_the_sky_key_and_resets_history() {
    let mut scene = Scene::live(&[View::Dry, View::Dry]);
    let camera = scene.views[0].1;
    let other = scene.views[1].1;
    scene.app.world_mut().entity_mut(camera).insert((
        Msaa::Sample4,
        CameraEnvironment::sky_bundle(),
        ShadowFilteringMethod::Gaussian,
    ));
    scene.readback("warm sky and glass", |_, _| {});
    let id = scene.app.world().get::<RenderEntity>(camera).unwrap().id();
    let untouched = scene.app.world().get::<RenderEntity>(other).unwrap().id();
    let has_sky = |world: &World| {
        let view = world.get::<ExtractedView>(id).unwrap();
        world.resource::<ViewKeyCache>()[&view.retained_view_entity]
            .contains(MeshPipelineKey::ENVIRONMENT_MAP)
    };
    assert!(has_sky(scene.app.sub_app(RenderApp).world()));
    scene.app.world_mut().entity_mut(camera).insert((
        Msaa::Off,
        TemporalAntiAliasing::default(),
        NoBackgroundMotionVectors,
        ShadowFilteringMethod::Temporal,
    ));
    let deadline = Instant::now() + Duration::from_secs(60);
    let mut reset = None;
    let mut missing = 0;
    while reset.is_none() {
        assert!(Instant::now() < deadline, "timed out waiting for TAA");
        scene.app.update();
        let render = scene.app.sub_app(RenderApp).world();
        assert_eq!(render.get::<Msaa>(untouched), Some(&Msaa::Off));
        assert!(!render.get::<ExtractedCamera>(untouched).unwrap().hdr);
        assert!(has_sky(render));
        let view = render.get::<ExtractedView>(id).unwrap();
        let cache = render.resource::<PipelineCache>();
        missing += render.resource::<SpecializedMaterialPipelineCache>()
            [&view.retained_view_entity]
            .values()
            .filter(|&&pipeline| cache.get_render_pipeline(pipeline).is_none())
            .count();
        if render.get::<Msaa>(id) == Some(&Msaa::Off) {
            reset = Some(render.get::<TemporalAntiAliasing>(id).unwrap().reset);
        }
    }
    scene.readback("settled TAA", |_, _| {});
    assert_eq!(missing, 0, "missing visible materials during handoff");
    assert_eq!(reset, Some(true), "TAA reused stale history on activation");
    assert!(
        !scene
            .app
            .sub_app(RenderApp)
            .world()
            .get::<TemporalAntiAliasing>(id)
            .unwrap()
            .reset
    );
}

/// Changing one's mind or pausing the camera must not expose incomplete
/// variants, even when several requests reuse the same compiling pipelines.
#[test]
#[ignore = "requires a graphics adapter for mid-switch camera lifecycle changes"]
fn interrupted_switch_uses_the_latest_request() {
    let mut scene = Scene::live(&[View::Dry]);
    let camera = scene.views[0].1;
    scene.readback("warm initial camera", |_, _| {});
    let id = scene.app.world().get::<RenderEntity>(camera).unwrap().id();
    let mut missing = 0;
    for (msaa, hdr, enabled) in [
        (Msaa::Sample4, false, true),
        (Msaa::Off, false, true),
        (Msaa::Sample4, true, true),
        (Msaa::Sample4, true, false),
        (Msaa::Sample4, true, true),
        (Msaa::Sample4, false, true),
    ] {
        let mut entity = scene.app.world_mut().entity_mut(camera);
        entity.get_mut::<Camera>().unwrap().is_active = enabled;
        entity.insert(msaa);
        if hdr {
            entity.insert(Hdr);
        } else {
            entity.remove::<Hdr>();
        }
        scene.app.update();
        let render = scene.app.sub_app(RenderApp).world();
        if !enabled {
            assert!(render.get::<ExtractedCamera>(id).is_none());
            continue;
        }
        let view = render.get::<ExtractedView>(id).unwrap();
        let cache = render.resource::<PipelineCache>();
        missing += render.resource::<SpecializedMaterialPipelineCache>()
            [&view.retained_view_entity]
            .values()
            .filter(|&&pipeline| cache.get_render_pipeline(pipeline).is_none())
            .count();
    }
    scene.readback("settled final request", |_, _| {});
    let render = scene.app.sub_app(RenderApp).world();
    assert_eq!(missing, 0, "reactivation exposed a pending material");
    assert_eq!(render.get::<Msaa>(id), Some(&Msaa::Sample4));
    assert!(!render.get::<ExtractedCamera>(id).unwrap().hdr);
}
