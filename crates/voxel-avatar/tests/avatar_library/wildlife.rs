//! Headless asset-lifetime and opt-in hardware readback checks for the shipped wildlife rigs.

use bevy::{
    mesh::skinning::{SkinnedMesh, SkinnedMeshInverseBindposes},
    prelude::*,
    state::app::StatesPlugin,
    time::TimeUpdateStrategy,
};
use std::{
    collections::{BTreeMap, HashSet},
    time::{Duration, Instant},
};
use voxel_assets::Translations;
use voxel_avatar::{AvatarPlugin, HandGrip, HidePlayerAvatar, WildlifeRig};
use voxel_core::{AnimalAction, AnimalKind, GameState};
use voxel_player::{
    AnimalMotion, AnimalTarget, CameraMode, InventoryMenu, PlayerView,
    ViewToRestore,
};
use voxel_ui::GameSettings;
use voxel_ysm::{animation::NumericClips, geometry::Geometry, pose::Pose};

/// Install the public avatar pipeline with wearable models disabled, as in terrain captures.
fn wildlife(app: &mut App) {
    app.init_resource::<PlayerView>()
        .init_resource::<ViewToRestore>()
        .init_resource::<CameraMode>()
        .init_resource::<InventoryMenu>()
        .init_resource::<GameSettings>()
        .init_resource::<Translations>()
        .init_resource::<ButtonInput<KeyCode>>()
        .insert_resource(HidePlayerAvatar)
        .insert_state(GameState::InGame)
        .add_plugins(AvatarPlugin);
}

/// Use deterministic frame intervals longer than the pose blend when measuring contacts.
fn headless() -> App {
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
    .insert_resource(TimeUpdateStrategy::ManualDuration(
        Duration::from_millis(125),
    ));
    wildlife(&mut app);
    app
}

/// The authored model and track data, loaded independently of the Bevy asset stores.
struct AuthoredRig {
    kind: AnimalKind,
    geometry: Geometry,
    clips: NumericClips,
}

impl AuthoredRig {
    /// Load one reference per species, shared by all of its observed poses.
    fn load(kind: AnimalKind) -> Self {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../assets/wildlife")
            .join(kind.name());
        let geometry = Geometry::parse(
            &std::fs::read(dir.join("body.geo.json"))
                .expect("bundled geometry"),
        )
        .expect("valid body geometry");
        let clips = NumericClips::parse(
            &std::fs::read(dir.join("motion.animation.json"))
                .expect("bundled animation"),
            &geometry.skeleton,
        )
        .expect("valid motion clips");
        Self {
            kind,
            geometry,
            clips,
        }
    }

    /// Physical stride per authored cycle, as specified for each supported gait.
    fn strides(&self) -> &'static [(AnimalAction, f32)] {
        use AnimalAction::{Flee, Follow, Wade, Walk};
        match self.kind {
            AnimalKind::Sailbuck => {
                &[(Walk, 1.0284), (Follow, 1.1349), (Flee, 1.1349)]
            },
            AnimalKind::Hazelcurl => {
                &[(Walk, 0.3975), (Follow, 0.4138), (Flee, 0.4219)]
            },
            AnimalKind::Reedheron => &[
                (Walk, 0.7160),
                (Follow, 0.9325),
                (Flee, 1.1379),
                (Wade, 0.6526),
            ],
        }
    }

    /// Compare displayed joints to the authored track, using action age or cyclic phase.
    fn assert_pose(
        &self,
        world: &World,
        root: Entity,
        action: AnimalAction,
        phase: f32,
    ) {
        let Self {
            kind,
            geometry,
            clips,
        } = self;
        let mut pose = Pose::default();
        let (length, _) = clips.timing(action.clip()).expect("authored clip");
        let seconds = if action == AnimalAction::Eat {
            phase
        } else {
            phase * length
        };
        clips.sample(action.clip(), seconds, &mut pose);
        let skin = world.get::<SkinnedMesh>(root).expect("skinned animal");
        assert_eq!(skin.joints.len(), geometry.skeleton.bones.len());
        for (index, &joint) in skin.joints.iter().enumerate() {
            let (offset, turn, scale) =
                pose.local(&geometry.skeleton, index as u16);
            let actual =
                world.get::<Transform>(joint).expect("joint transform");
            assert!(
                actual.translation.abs_diff_eq(offset, 0.0001)
                    && actual.rotation.abs_diff_eq(turn, 0.0001)
                    && actual.scale.abs_diff_eq(scale, 0.0001),
                "{kind:?} {action:?} joint {index}"
            );
        }
    }

    /// Warm up a cycle, then sample world-space joints through the entire next stride.
    fn cycle(
        &self,
        app: &mut App,
        root: Entity,
        action: AnimalAction,
        stride: f32,
    ) -> Vec<Vec<GlobalTransform>> {
        let joints = app
            .world()
            .get::<SkinnedMesh>(root)
            .expect("loaded skin")
            .joints
            .clone();
        app.world_mut().entity_mut(root).insert((
            AnimalMotion {
                action,
                elapsed: 0.,
                reset: true,
            },
            Transform::default(),
        ));
        app.update();
        app.world_mut()
            .get_mut::<AnimalMotion>(root)
            .expect("motion")
            .reset = false;
        let mut frames = Vec::with_capacity(129);
        for sample in 1..=256 {
            app.world_mut()
                .get_mut::<Transform>(root)
                .expect("root")
                .translation
                .z = -stride * sample as f32 / 128.;
            app.update();
            // Detect a wrong gait even if its foot also happens to be planted.
            if sample == 144 {
                self.assert_pose(app.world(), root, action, 0.125);
            }
            if sample >= 128 {
                frames.push(
                    joints
                        .iter()
                        .map(|&joint| {
                            *app.world()
                                .get::<GlobalTransform>(joint)
                                .expect("propagated joint")
                        })
                        .collect(),
                );
            }
        }
        frames
    }
}

/// Twenty-four independent roots must share exactly three complete GPU rigs and no grips.
#[test]
fn wildlife_rigs_share_assets_and_release_joint_hierarchies() {
    let mut app = headless();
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
    let models = AnimalKind::ALL
        .into_iter()
        .map(|kind| (kind, AuthoredRig::load(kind)))
        .collect::<BTreeMap<_, _>>();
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
        let kind = world.get::<AnimalTarget>(entity).unwrap().kind;
        models[&kind].assert_pose(world, entity, AnimalAction::Eat, 0.2);
    }
    assert_eq!(
        (meshes.len(), materials.len(), binds.len(), joints.len()),
        (3, 3, 3, 8 * 46)
    );
    assert_eq!(world.query::<&HandGrip>().iter(world).count(), 0);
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
    // Allow the asset stores to process the last strong handles released on exit.
    for _ in 0..3 {
        app.update();
    }
    let world = app.world();
    assert!(
        meshes
            .into_iter()
            .all(|id| !world.resource::<Assets<Mesh>>().contains(id))
    );
    assert!(
        materials.into_iter().all(|id| !world
            .resource::<Assets<StandardMaterial>>()
            .contains(id))
    );
    assert!(binds.into_iter().all(|id| {
        !world
            .resource::<Assets<SkinnedMeshInverseBindposes>>()
            .contains(id)
    }));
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
                // AvatarPlugin also registers UI shaders from the workspace asset pack.
                .set(AssetPlugin {
                    file_path: concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets").into(),
                    ..default()
                })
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
        .insert_resource(
            bevy::time::TimeUpdateStrategy::ManualDuration(
                Duration::from_millis(4),
            ),
        );
        wildlife(&mut app);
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
        // Reset the per-life offset so the rendered joints have a known reference phase.
        studio
            .app
            .world_mut()
            .get_mut::<AnimalMotion>(root)
            .unwrap()
            .reset = true;
        studio.app.update();
        studio
            .app
            .world_mut()
            .get_mut::<AnimalMotion>(root)
            .unwrap()
            .reset = false;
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
        let rig = AuthoredRig::load(kind);
        let (_, stride) = rig
            .strides()
            .iter()
            .find(|(action, _)| *action == AnimalAction::Walk)
            .unwrap();
        rig.assert_pose(
            studio.app.world(),
            root,
            AnimalAction::Walk,
            (distance * 5. / stride).fract(),
        );
        studio.app.world_mut().despawn(root);
        assert_eq!(differences(&background, &studio.read()).0, 0);
    }
}

/// A planted toe or heel must stay fixed as the actual distance-driven root advances.
#[test]
fn planted_feet_hold_their_horizontal_contact_through_each_stance() {
    let mut app = headless();
    let mut worst = 0_f32;
    for kind in AnimalKind::ALL {
        let rig = AuthoredRig::load(kind);
        let geometry = &rig.geometry;
        let feet: &[&str] = match kind {
            AnimalKind::Sailbuck => {
                &["fore_l_shin", "fore_r_shin", "hind_l_shin", "hind_r_shin"]
            },
            AnimalKind::Hazelcurl => &["fore_l", "fore_r", "hind_l", "hind_r"],
            AnimalKind::Reedheron => &["shin_l", "shin_r"],
        };
        let root = app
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
        let deadline = Instant::now() + Duration::from_secs(8);
        while app.world().get::<SkinnedMesh>(root).is_none() {
            app.update();
            assert!(Instant::now() < deadline, "missing {kind:?} skin");
            std::thread::yield_now();
        }
        for &(action, stride) in rig.strides() {
            let frames = rig.cycle(&mut app, root, action, stride);
            let vertex = |frame: usize, index: usize| {
                let joint = usize::from(geometry.mesh.joints[index]);
                let local = Vec3::from(geometry.mesh.positions[index])
                    - geometry.skeleton.bones[joint].pivot;
                frames[frame][joint].transform_point(local) * 16.
            };
            let mut slips = Vec::new();
            for &bone in feet {
                let mut count = 0;
                for start in [0, 32, 64, 96] {
                    // Select one vertex at mid-stance and keep tracking it across the heel/toe roll.
                    let (index, low) = geometry
                        .mesh
                        .joints
                        .iter()
                        .enumerate()
                        .filter(|(_, j)| {
                            geometry.skeleton.bones[usize::from(**j)].name
                                == bone
                        })
                        .map(|(i, _)| (i, vertex(start + 16, i).y))
                        .min_by(|a, b| a.1.total_cmp(&b.1))
                        .expect("bound foot");
                    if low > 0.08 {
                        continue;
                    }
                    count += 1;
                    let mut min = f32::INFINITY;
                    let mut max = f32::NEG_INFINITY;
                    for sample in start..=start + 32 {
                        let point = vertex(sample, index);
                        assert!(
                            point.y.abs() <= 0.1,
                            "{kind:?}/{action:?} {bone} {sample} {point}"
                        );
                        min = min.min(point.z);
                        max = max.max(point.z);
                    }
                    slips.push(max - min);
                    worst = worst.max(max - min);
                }
                assert_eq!(count, 2, "{kind:?}/{action:?} {bone}");
            }
            println!(
                "{kind:?}/{action:?} stride={stride:.4}, slip={slips:.4?}"
            );
        }
        app.world_mut().despawn(root);
    }
    assert!(
        worst <= 0.5,
        "worst planted vertex slip {worst} model units"
    );
}
