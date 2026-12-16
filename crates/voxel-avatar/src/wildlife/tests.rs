//! Headless asset-lifetime and opt-in hardware readback checks for the shipped wildlife rigs.

use super::*;
use bevy::{mesh::skinning::SkinnedMesh, state::app::StatesPlugin};
use std::{
    collections::HashSet,
    time::{Duration, Instant},
};

/// Twenty-four independent roots must share exactly three complete GPU rigs and no grips.
#[test]
fn wildlife_rigs_share_assets_and_release_joint_hierarchies() {
    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins,
        StatesPlugin,
        AssetPlugin::default(),
        TransformPlugin,
    ))
    .init_asset::<Mesh>()
    .init_asset::<Image>()
    .init_asset::<StandardMaterial>()
    .init_asset::<SkinnedMeshInverseBindposes>()
    .insert_state(GameState::InGame)
    .add_plugins(WildlifePlugin);
    let mut roots = Vec::new();
    for (id, kind) in AnimalKind::ALL.into_iter().cycle().take(24).enumerate() {
        roots.push(
            app.world_mut()
                .spawn((
                    AnimalTarget {
                        id: id as u64 + 1,
                        kind,
                        full: false,
                    },
                    AnimalMotion {
                        action: AnimalAction::Eat,
                        elapsed: 0.2,
                        reset: false,
                    },
                    Transform::from_xyz(id as f32 * 0.5, 0., 0.),
                    Visibility::Inherited,
                ))
                .id(),
        );
    }
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        app.update();
        if roots
            .iter()
            .all(|&root| app.world().get::<WildlifeRig>(root).is_some())
        {
            break;
        }
        assert!(Instant::now() < deadline, "missing rigs");
        std::thread::yield_now();
    }
    let world = app.world_mut();
    let mut meshes = HashSet::new();
    let mut materials = HashSet::new();
    let mut binds = HashSet::new();
    let mut joints = HashSet::new();
    for &entity in &roots {
        meshes.insert(world.get::<Mesh3d>(entity).expect("no fallback").0.id());
        materials.insert(
            world
                .get::<MeshMaterial3d<StandardMaterial>>(entity)
                .unwrap()
                .0
                .id(),
        );
        let skin = world.get::<SkinnedMesh>(entity).unwrap();
        binds.insert(skin.inverse_bindposes.id());
        for &joint in &skin.joints {
            assert!(joints.insert(joint));
        }
        assert_eq!(
            world.get::<WildlifeRig>(entity).unwrap().clip,
            AnimalAction::Eat
        );
    }
    assert_eq!(
        (meshes.len(), materials.len(), binds.len(), joints.len()),
        (3, 3, 3, 8 * 46)
    );
    assert_eq!(world.query::<&crate::HandGrip>().iter(world).count(), 0);
    for model in world.resource::<WildlifeAssets>().ready.values() {
        assert!(matches!(model, Model::Skinned { clips: Some(_), .. }));
    }
    // A live toggle must keep the handles shared and restore PBR shading on return.
    for options in [
        voxel_render::ShaderOptions::classic(),
        voxel_render::ShaderProfile::High.options(),
    ] {
        app.insert_resource(options);
        app.update();
        let store = app.world().resource::<Assets<StandardMaterial>>();
        for &id in &materials {
            let material = store.get(id).expect("same skin after toggle");
            assert_eq!(material.unlit, options.classic);
            assert_eq!(material.emissive, LinearRgba::BLACK);
        }
    }
    let world = app.world_mut();
    for root in roots {
        world.despawn(root);
    }
    assert!(joints.iter().all(|&joint| world.get_entity(joint).is_err()));
    world
        .resource_mut::<NextState<GameState>>()
        .set(GameState::Title);
    app.update();
    assert!(app.world().resource::<WildlifeAssets>().ready.is_empty());
}

/// Offscreen renderer with the same mesh, material and animation plugin as the game.
struct Studio {
    app: App,
    target: Handle<Image>,
}

impl Studio {
    /// Create a texture-backed camera with a lit, shadow-receiving floor and no window backend.
    fn new() -> Self {
        use bevy::{
            app::PluginsState,
            camera::RenderTarget,
            render::{
                RenderPlugin,
                pipelined_rendering::PipelinedRenderingPlugin,
                render_resource::{TextureFormat, TextureUsages},
            },
            window::ExitCondition,
            winit::WinitPlugin,
        };
        let mut app = App::new();
        app.add_plugins(
            DefaultPlugins
                .set(WindowPlugin {
                    primary_window: None,
                    exit_condition: ExitCondition::DontExit,
                    ..default()
                })
                .set(RenderPlugin {
                    synchronous_pipeline_compilation: true,
                    ..default()
                })
                .disable::<WinitPlugin>()
                .disable::<PipelinedRenderingPlugin>()
                .disable::<bevy::audio::AudioPlugin>(),
        )
        .insert_state(GameState::InGame)
        .add_plugins(WildlifePlugin)
        .insert_resource(
            bevy::time::TimeUpdateStrategy::ManualDuration(
                Duration::from_millis(4),
            ),
        );
        let deadline = Instant::now() + Duration::from_secs(45);
        while app.plugins_state() == PluginsState::Adding {
            assert!(Instant::now() < deadline, "renderer startup");
            bevy::tasks::tick_global_task_pools_on_main_thread();
        }
        app.finish();
        app.cleanup();
        let mut image = Image::new_target_texture(
            640,
            480,
            TextureFormat::Rgba8UnormSrgb,
            None,
        );
        image.texture_descriptor.usage |= TextureUsages::COPY_SRC;
        let target = app.world_mut().resource_mut::<Assets<Image>>().add(image);
        app.world_mut().spawn((
            Camera3d::default(),
            Msaa::Off,
            RenderTarget::Image(target.clone().into()),
            Transform::from_xyz(0., 1.7, 4.1)
                .looking_at(Vec3::Y * 0.82, Vec3::Y),
        ));
        app.world_mut().spawn((
            DirectionalLight {
                illuminance: 18000.,
                shadow_maps_enabled: true,
                ..default()
            },
            Transform::from_xyz(-3., 6., 3.).looking_at(Vec3::ZERO, Vec3::Y),
        ));
        let floor = app
            .world_mut()
            .resource_mut::<Assets<Mesh>>()
            .add(Plane3d::default().mesh().size(16., 16.));
        let mat = app
            .world_mut()
            .resource_mut::<Assets<StandardMaterial>>()
            .add(StandardMaterial {
                base_color: Color::srgb(0.55, 0.55, 0.55),
                perceptual_roughness: 1.,
                ..default()
            });
        app.world_mut().spawn((Mesh3d(floor), MeshMaterial3d(mat)));
        Self { app, target }
    }

    /// Read native RGBA bytes after skin and shadow pipelines have received the latest pose.
    fn read(&mut self) -> Vec<u8> {
        use bevy::render::view::screenshot::{Screenshot, ScreenshotCaptured};
        for _ in 0..8 {
            self.app.update();
        }
        let (tx, rx) = std::sync::mpsc::channel();
        self.app
            .world_mut()
            .spawn(Screenshot::image(self.target.clone()))
            .observe(move |event: On<'_, '_, ScreenshotCaptured>| {
                tx.send(event.image.data.clone().expect("readback image"))
                    .expect("frame receiver");
            });
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            self.app.update();
            if let Ok(bytes) = rx.try_recv() {
                return bytes;
            }
            assert!(
                Instant::now() < deadline,
                "wildlife GPU readback timed out"
            );
        }
    }
}

/// Ignore tone-mapper roundoff while distinguishing warm pelts and the blue heron.
fn differences(background: &[u8], body: &[u8]) -> (usize, usize, usize) {
    assert_eq!(body.len(), 640 * 480 * 4);
    let (mut changed, mut warm, mut cool) = (0, 0, 0);
    for (i, (old, new)) in background
        .as_chunks::<4>()
        .0
        .iter()
        .zip(body.as_chunks::<4>().0)
        .enumerate()
    {
        if old.iter().zip(new).all(|(a, b)| a.abs_diff(*b) < 12) {
            continue;
        }
        changed += 1;
        // A conservative animated bounding box must not lose a tail at the frame edges.
        assert!((2..638).contains(&(i % 640)) && (2..478).contains(&(i / 640)));
        warm += usize::from(new[0].saturating_sub(new[2]) > 18);
        cool += usize::from(new[2].saturating_sub(new[0]) > 12);
    }
    (changed, warm, cool)
}

/// Capture four views, a live stride and a no-shadow control with the production rigs.
#[test]
#[ignore = "requires offscreen GPU skinning, shadow maps and texture readback"]
fn wildlife_gpu_turnarounds_and_gait() {
    use bevy::light::NotShadowCaster;
    let mut studio = Studio::new();
    let background = studio.read();
    for kind in AnimalKind::ALL {
        let root = studio
            .app
            .world_mut()
            .spawn((
                AnimalTarget {
                    id: 1,
                    kind,
                    full: false,
                },
                AnimalMotion::default(),
                Transform::default(),
                Visibility::Inherited,
            ))
            .id();
        let mut previous = Vec::new();
        for turn in 0..4 {
            studio
                .app
                .world_mut()
                .get_mut::<Transform>(root)
                .expect("root")
                .rotation = Quat::from_rotation_y(
                turn as f32 * std::f32::consts::FRAC_PI_2,
            );
            let frame = studio.read();
            assert!(studio.app.world().get::<SkinnedMesh>(root).is_some());
            let (pixels, warm, cool) = differences(&background, &frame);
            println!(
                "{kind:?} quarter={turn} coverage={pixels} warm={warm} cool={cool}"
            );
            assert!(pixels > 700);
            if kind == AnimalKind::Reedheron {
                assert!(cool > 150);
            } else {
                assert!(warm > 350);
            }
            if turn > 0 {
                assert!(differences(&previous, &frame).0 > 400);
            }
            previous = frame;
        }
        studio
            .app
            .world_mut()
            .entity_mut(root)
            .insert(NotShadowCaster);
        let unshadowed = studio.read();
        assert!(
            differences(&previous, &unshadowed).0 > 20,
            "missing {kind:?} shadow"
        );
        // Move at a fixed physical speed; the runtime determines each species' stride.
        let distance = 0.08;
        studio
            .app
            .world_mut()
            .get_mut::<AnimalMotion>(root)
            .expect("action")
            .action = AnimalAction::Walk;
        for _ in 0..5 {
            studio
                .app
                .world_mut()
                .get_mut::<Transform>(root)
                .expect("walking root")
                .translation
                .x += distance;
            let frame = studio.read();
            assert!(differences(&background, &frame).0 > 700);
        }
        assert_eq!(
            studio
                .app
                .world()
                .get::<WildlifeRig>(root)
                .expect("walking rig")
                .clip,
            AnimalAction::Walk
        );
        studio.app.world_mut().despawn(root);
        assert_eq!(differences(&background, &studio.read()).0, 0);
    }
}

/// Track the same skinned vertex through its parent chain, in authored model units.
fn foot_vertex(
    geometry: &voxel_ysm::geometry::Geometry,
    pose: &Pose,
    index: usize,
) -> Vec3 {
    let skeleton = &geometry.skeleton;
    let mut joint = geometry.mesh.joints[index];
    let mut point = Vec3::from(geometry.mesh.positions[index])
        - skeleton.bones[usize::from(joint)].pivot;
    loop {
        let (offset, turn, scale) = pose.local(skeleton, joint);
        point = turn * (point * scale) + offset;
        let Some(parent) = skeleton.bones[usize::from(joint)].parent else {
            return point * 16.;
        };
        joint = parent;
    }
}

/// A planted toe or heel must stay fixed as the actual distance-driven root advances.
#[test]
fn planted_feet_hold_their_horizontal_contact_through_each_stance() {
    use voxel_ysm::geometry::Geometry;
    let mut worst = 0_f32;
    for kind in AnimalKind::ALL {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../assets/wildlife")
            .join(kind.name());
        let geometry =
            Geometry::parse(&std::fs::read(dir.join("body.geo.json")).unwrap())
                .unwrap();
        let clips = NumericClips::parse(
            &std::fs::read(dir.join("motion.animation.json")).unwrap(),
            &geometry.skeleton,
        )
        .unwrap();
        let feet: &[&str] = match kind {
            AnimalKind::Sailbuck => {
                &["fore_l_shin", "fore_r_shin", "hind_l_shin", "hind_r_shin"]
            },
            AnimalKind::Hazelcurl => &["fore_l", "fore_r", "hind_l", "hind_r"],
            AnimalKind::Reedheron => &["shin_l", "shin_r"],
        };
        let target = AnimalTarget {
            id: 1,
            kind,
            full: false,
        };
        for action in [
            AnimalAction::Walk,
            AnimalAction::Follow,
            AnimalAction::Flee,
            AnimalAction::Wade,
        ] {
            let Some((duration, _)) = clips.timing(action.clip()) else {
                continue;
            };
            let motion = AnimalMotion {
                action,
                elapsed: 0.,
                reset: false,
            };
            let mut rig = WildlifeRig::builder().last_feet(Vec3::ZERO).build();
            // Measure the production phase response instead of copying its stride table.
            assert_eq!(
                rig.advance(&target, &motion, Vec3::NEG_Z * 0.125, 1.),
                action
            );
            let stride = 0.125 / rig.phase;
            let mut pose = Pose::default();
            let mut slips = Vec::new();
            let mut travel = Vec::new();
            for &bone in feet {
                let mut count = 0;
                for quarter in 0..4 {
                    // The foot rolls from heel to toe at mid-stance. Pick one vertex at
                    // each contact interval's midpoint and never switch it between frames.
                    let phase = quarter as f32 * 0.25;
                    clips.sample(
                        action.clip(),
                        duration * (phase + 0.125),
                        &mut pose,
                    );
                    let (index, low) = geometry
                        .mesh
                        .joints
                        .iter()
                        .enumerate()
                        .filter(|(_, j)| {
                            geometry.skeleton.bones[usize::from(**j)].name
                                == bone
                        })
                        .map(|(i, _)| (i, foot_vertex(&geometry, &pose, i).y))
                        .min_by(|a, b| a.1.total_cmp(&b.1))
                        .expect("bound foot");
                    if low > 0.08 {
                        continue;
                    }
                    count += 1;
                    let mut min = f32::INFINITY;
                    let mut max = f32::NEG_INFINITY;
                    let mut origin = 0.;
                    for sample in 0..=32 {
                        let step = sample as f32 / 128.;
                        clips.sample(
                            action.clip(),
                            duration * (phase + step),
                            &mut pose,
                        );
                        let point = foot_vertex(&geometry, &pose, index);
                        assert!(
                            point.y.abs() <= 0.1,
                            "{kind:?}/{action:?} {bone} {phase} {step} {point}"
                        );
                        if sample == 0 {
                            origin = point.z;
                        }
                        if sample == 32 {
                            travel.push(point.z - origin);
                        }
                        let z = point.z - step * stride * 16.;
                        min = min.min(z);
                        max = max.max(z);
                    }
                    slips.push(max - min);
                    worst = worst.max(max - min);
                }
                assert_eq!(count, 2, "{kind:?}/{action:?} {bone}");
            }
            println!(
                "{kind:?}/{action:?} stride={stride:.4}, travel={travel:.4?}, slip={slips:.4?}"
            );
        }
    }
    assert!(
        worst <= 0.5,
        "worst planted vertex slip {worst} model units"
    );
}
