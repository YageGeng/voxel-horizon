//! YSM's built-in controller chain: what plays, how layers combine, and transitions.

use std::collections::HashMap;
use std::sync::Arc;

use glam::Vec3;
use voxel_ysm::controller::{Animator, FrameInput, HandInput};
use voxel_ysm::molang::Program;
use voxel_ysm::pack::{Diagnostics, Fallback, Manifest, Pack};
use voxel_ysm::{EntityState, MainState};

/// A pack whose skeleton is `Body`, `RightArm` and `Head` with child `Head2`, animated by
/// `animations` (the JSON object under `"animations"`).
fn pack(animations: &str) -> Arc<Pack> {
    pack_with_arm(animations, None, &[])
}

/// [`pack`], plus first-person arms (a `RightArm` bone) animated by `arm_animations` when
/// given, and the named model-relative function files.
fn pack_with_arm(
    animations: &str,
    arm_animations: Option<&str>,
    scripts: &[(&str, &str)],
) -> Arc<Pack> {
    let manifest = if arm_animations.is_some() {
        br#"{"spec":2,"properties":{"origin_ver":"2.6.5"},
        "files":{"player":{"model":{"main":"main.json","arm":"arm.json"},
        "animation":{"main":"main.animation.json","fp_arm":"arm.animation.json"},
        "texture":["skin.png"]}}}"#
            .as_slice()
    } else {
        br#"{"spec":2,"properties":{"origin_ver":"2.6.5"},
        "files":{"player":{"model":{"main":"main.json"},
        "animation":{"main":"main.animation.json"},"texture":["skin.png"]}}}"#
            .as_slice()
    };
    let geometry = br#"{"format_version":"1.12.0","minecraft:geometry":[{
        "description":{"texture_width":64,"texture_height":64},
        "bones":[{"name":"Body","pivot":[0,12,0]},
                 {"name":"RightArm","pivot":[-5,22,0]},
                 {"name":"Head","pivot":[0,24,0]},
                 {"name":"Head2","parent":"Head","pivot":[0,28,0]}]}]}"#;
    let animation_file = |animations: &str| {
        format!(r#"{{"format_version":"1.8.0","animations":{animations}}}"#)
            .into_bytes()
    };
    let mut files = HashMap::from([
        ("main.json".to_owned(), geometry.to_vec()),
        ("main.animation.json".to_owned(), animation_file(animations)),
    ]);
    if let Some(arm_animations) = arm_animations {
        let arm = br#"{"format_version":"1.12.0","minecraft:geometry":[{
            "description":{"texture_width":64,"texture_height":64},
            "bones":[{"name":"RightArm","pivot":[-5,22,0]}]}]}"#;
        files.insert("arm.json".to_owned(), arm.to_vec());
        files.insert(
            "arm.animation.json".to_owned(),
            animation_file(arm_animations),
        );
    }
    files.extend(
        scripts.iter().map(|(path, script)| {
            (path.to_string(), script.as_bytes().to_vec())
        }),
    );
    let (pack, diagnostics) =
        Pack::build(Manifest::parse(manifest).expect("manifest"), &files, None)
            .expect("builds");
    assert_eq!(diagnostics.summary(), None);
    Arc::new(pack)
}

/// Drives an animator frame by frame.
struct Rig {
    animator: Animator,
    pack: Arc<Pack>,
    state: EntityState,
    main_hand: HandInput,
    off_hand: HandInput,
    /// Whether moving leaves the extra animation playing.
    locked: bool,
}

impl Rig {
    /// A rig over `animations`, standing idle with empty hands.
    fn new(animations: &str) -> Self {
        Self::of(pack(animations))
    }

    /// A rig over `animations`, the controllers `controllers` (the JSON object under
    /// `"animation_controllers"`), the function files `functions` (model path, source) and
    /// animations completed from `fallback`.
    fn with_controllers(
        animations: &str,
        controllers: &str,
        functions: &[(&str, &str)],
        fallback: Option<&Fallback>,
    ) -> Self {
        let (rig, diagnostics) = Self::load_controllers(
            animations,
            controllers,
            functions,
            fallback,
        );
        assert_eq!(diagnostics.summary(), None);
        rig
    }

    /// Loads the same controller fixture while retaining any recoverable model diagnostics.
    fn load_controllers(
        animations: &str,
        controllers: &str,
        functions: &[(&str, &str)],
        fallback: Option<&Fallback>,
    ) -> (Self, Diagnostics) {
        let manifest = br#"{"spec":2,"properties":{"origin_ver":"2.6.5"},
            "files":{"player":{"model":{"main":"main.json"},
            "animation":{"main":"main.animation.json"},"texture":["skin.png"],
            "animation_controllers":["c.json"]}}}"#;
        let geometry = br#"{"format_version":"1.12.0","minecraft:geometry":[{
            "description":{"texture_width":64,"texture_height":64},
            "bones":[{"name":"Body","pivot":[0,12,0]},
                     {"name":"RightArm","pivot":[-5,22,0]},
                     {"name":"Head","pivot":[0,24,0]},
                     {"name":"Head2","parent":"Head","pivot":[0,28,0]}]}]}"#;
        let mut files = HashMap::from([
            ("main.json".to_owned(), geometry.to_vec()),
            (
                "main.animation.json".to_owned(),
                format!(r#"{{"format_version":"1.8.0","animations":{animations}}}"#)
                    .into_bytes(),
            ),
            (
                "c.json".to_owned(),
                format!(
                    r#"{{"format_version":"1.10.0","animation_controllers":{controllers}}}"#
                )
                .into_bytes(),
            ),
        ]);
        for (path, source) in functions {
            files.insert((*path).to_owned(), source.as_bytes().to_vec());
        }
        let (pack, diagnostics) = Pack::build(
            Manifest::parse(manifest).expect("manifest"),
            &files,
            fallback,
        )
        .expect("builds");
        (Self::of(Arc::new(pack)), diagnostics)
    }

    /// A rig over `pack`, standing idle with empty hands.
    fn of(pack: Arc<Pack>) -> Self {
        Self {
            animator: Animator::new(Arc::clone(&pack), 1),
            pack,
            state: EntityState::builder().on_ground(true).build(),
            main_hand: HandInput::default(),
            off_hand: HandInput::default(),
            locked: false,
        }
    }

    /// Advances one frame of `dt` seconds.
    fn step(&mut self, dt: f32) {
        let input = FrameInput::builder()
            .state(&self.state)
            .main_hand(&self.main_hand)
            .off_hand(&self.off_hand)
            .dt(dt)
            .extra_locked(self.locked)
            .build();
        self.animator.update(&input);
    }

    /// Advances `seconds` in frames of 0.01 s.
    fn run(&mut self, seconds: f32) {
        for _ in 0..(seconds / 0.01).round() as i32 {
            self.step(0.01);
        }
    }

    /// The pose offsets of bone `name`: (rotation in degrees, position, scale).
    fn bone(&self, name: &str) -> (Vec3, Vec3, Vec3) {
        let bone = self.pack.main.skeleton.find(name).expect("bone");
        let pose = self.animator.pose().bone(bone);
        (
            pose.rotation.map(f32::to_degrees),
            pose.position,
            pose.scale,
        )
    }

    /// The X rotation offset of `name` in Bedrock degrees (YSM negates X internally).
    fn pitch(&self, name: &str) -> f32 {
        -self.bone(name).0.x
    }
}

/// An animation setting `bone`'s X rotation to `degrees` (Bedrock's sign) and looping.
fn hold(bone: &str, degrees: f32) -> String {
    format!(
        r#"{{"loop":true,"bones":{{"{bone}":{{"rotation":[{degrees},0,0]}}}}}}"#
    )
}

/// Asserts `actual` is within 0.05 of `expected`.
fn near(actual: f32, expected: f32) {
    assert!((actual - expected).abs() < 0.05, "{actual} != {expected}");
}

/// Water, air, sprint and walking pick the main state in YSM's order.
#[test]
fn main_state_priority() {
    let state = |water: bool, ground: bool, speed: f32, sprint: bool| {
        EntityState::builder()
            .in_water(water)
            .on_ground(ground)
            .ground_speed(speed)
            .sprinting(sprint)
            .build()
            .main_state()
    };
    assert_eq!(state(true, false, 3., false), MainState::Swim);
    assert_eq!(state(true, false, 0., false), MainState::SwimStand);
    assert_eq!(state(false, false, 3., false), MainState::Jump);
    assert_eq!(state(false, true, 3., true), MainState::Run);
    assert_eq!(state(false, true, 3., false), MainState::Walk);
    assert_eq!(state(false, true, 0.1, false), MainState::Idle);
    assert_eq!(state(true, true, 3., false), MainState::Walk);
}

/// A model without the chosen main animation plays `idle`.
#[test]
fn missing_main_animation_plays_idle() {
    let mut rig = Rig::new(&format!(r#"{{"idle":{}}}"#, hold("Body", 10.)));
    rig.state.ground_speed = 3.;
    rig.run(0.3);
    assert_eq!(rig.animator.main_state(), MainState::Walk);
    near(rig.pitch("Body"), 10.);
}

/// Holding looks up the item, then its category, then the empty hand.
#[test]
fn hold_lookup_prefers_item_then_category() {
    let animations = format!(
        r#"{{"hold_mainhand$horizon:a":{},"hold_mainhand:pickaxe":{},"hold_mainhand:empty":{}}}"#,
        hold("RightArm", 10.),
        hold("RightArm", 20.),
        hold("RightArm", 30.)
    );
    let held = |item: Option<&str>, category: Option<&str>| {
        let mut rig = Rig::new(&animations);
        rig.main_hand = HandInput::builder()
            .item(item.map(str::to_owned))
            .category(category.map(str::to_owned))
            .build();
        rig.run(0.3);
        rig.pitch("RightArm")
    };
    near(held(Some("horizon:a"), Some("pickaxe")), 10.);
    near(held(Some("horizon:b"), Some("pickaxe")), 20.);
    near(held(Some("horizon:b"), Some("axe")), 0.);
    near(held(None, None), 30.);
}

/// A swing with no animation of its own falls back to `swing_hand`.
#[test]
fn swing_falls_back_to_swing_hand() {
    let mut rig =
        Rig::new(&format!(r#"{{"swing_hand":{}}}"#, hold("RightArm", 40.)));
    rig.main_hand = HandInput::builder()
        .category(Some("custom".to_owned()))
        .stroke(Some(0.))
        .build();
    rig.step(0.01);
    near(rig.pitch("RightArm"), 40.);
}

/// A hand's hold gives way while that hand swings.
#[test]
fn hold_pauses_while_swinging() {
    let mut rig = Rig::new(&format!(
        r#"{{"hold_mainhand:empty":{},"swing_hand":{}}}"#,
        hold("RightArm", 20.),
        hold("Body", 5.)
    ));
    rig.run(0.3);
    near(rig.pitch("RightArm"), 20.);
    rig.main_hand.stroke = Some(0.);
    rig.step(0.01);
    near(rig.pitch("RightArm"), 0.);
    near(rig.pitch("Body"), 5.);
}

/// Each new stroke starts the swing over.
#[test]
fn a_new_stroke_restarts_the_swing() {
    let mut rig = Rig::new(
        r#"{"swing_hand":{"animation_length":1,
            "bones":{"RightArm":{"rotation":{"0":[0,0,0],"1":[100,0,0]}}}}}"#,
    );
    for i in 0..50 {
        rig.main_hand.stroke = Some(i as f32 / 60.);
        rig.step(0.01);
    }
    near(rig.pitch("RightArm"), 50.);
    rig.main_hand.stroke = Some(0.02);
    rig.step(0.01);
    assert!(rig.pitch("RightArm") < 5., "{}", rig.pitch("RightArm"));
}

/// Main animations blend in over 0.1 s from the current pose to their first key.
#[test]
fn blend_in_reaches_the_first_key_after_a_tenth() {
    let mut rig =
        Rig::new(&format!(r#"{{"idle":{}}}"#, hold("RightArm", -30.)));
    rig.step(0.05);
    near(rig.pitch("RightArm"), -15.);
    rig.step(0.05);
    near(rig.pitch("RightArm"), -30.);
}

/// Parallel layers add their rotation but replace position.
#[test]
fn parallel_adds_rotation_but_overrides_position() {
    let mut rig = Rig::new(
        r#"{"idle":{"loop":true,"bones":{"Body":{"rotation":[10,0,0],"position":[16,0,0]}}},
            "parallel0":{"loop":true,"bones":{"Body":{"rotation":[5,0,0],"position":[32,0,0]}}}}"#,
    );
    rig.run(0.3);
    near(rig.pitch("Body"), 15.);
    let (_, position, _) = rig.bone("Body");
    assert!(
        position.abs_diff_eq(Vec3::new(-2., 0., 0.), 1e-4),
        "{position}"
    );
}

/// The head group takes the view's pitch and a yaw clamped to 85°.
#[test]
fn head_takes_view_pitch_and_clamped_yaw() {
    let mut rig = Rig::new("{}");
    rig.state.head_pitch = 20.;
    rig.state.head_yaw = 120.;
    rig.step(0.01);
    for bone in ["Head", "Head2"] {
        let (rotation, _, _) = rig.bone(bone);
        assert!(
            rotation.abs_diff_eq(Vec3::new(20., 85., 0.), 1e-3),
            "{bone} {rotation}"
        );
    }
    let (body, _, _) = rig.bone("Body");
    assert_eq!(body, Vec3::ZERO);
}

/// A layer that scales a bone to nothing still yields a finite transform.
#[test]
fn zero_scale_stays_finite() {
    let mut rig = Rig::new(
        r#"{"parallel0":{"loop":true,"bones":{"Body":{"scale":"!1"}}}}"#,
    );
    rig.step(0.01);
    let bone = rig.pack.main.skeleton.find("Body").expect("bone");
    let (translation, rotation, scale) =
        rig.animator.pose().local(&rig.pack.main.skeleton, bone);
    assert!(translation.is_finite() && rotation.is_finite());
    assert_eq!(scale, Vec3::ZERO);
}

/// A layer that stops fades back to the layers below over 0.15 s.
#[test]
fn ended_layer_fades_to_bind_in_015s() {
    let mut rig = Rig::new(&format!(
        r#"{{"hold_mainhand:pickaxe":{}}}"#,
        hold("RightArm", 20.)
    ));
    rig.main_hand.category = Some("pickaxe".to_owned());
    rig.main_hand.item = Some("horizon:pick".to_owned());
    rig.run(0.3);
    near(rig.pitch("RightArm"), 20.);
    rig.main_hand.category = Some("axe".to_owned());
    rig.step(0.075);
    near(rig.pitch("RightArm"), 10.);
    rig.step(0.075);
    near(rig.pitch("RightArm"), 0.);
}

/// The shipped default model animates through every state without a non-finite value, and
/// one update stays cheap.
#[test]
fn shipped_default_animates_finitely() {
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../assets/ysm/default");
    let (pack, _) = Pack::read_dir(&root).expect("loads");
    let pack = Arc::new(pack);
    let mut animator = Animator::new(Arc::clone(&pack), 9);
    let pick = HandInput::builder()
        .item(Some("horizon:stone_pickaxe".to_owned()))
        .category(Some("pickaxe".to_owned()))
        .build();
    let empty = HandInput::default();
    let states = [
        EntityState::builder().on_ground(true).build(),
        EntityState::builder()
            .on_ground(true)
            .ground_speed(4.3)
            .build(),
        EntityState::builder()
            .on_ground(true)
            .ground_speed(5.6)
            .sprinting(true)
            .build(),
        EntityState::builder().vertical_speed(3.).build(),
        EntityState::builder()
            .in_water(true)
            .ground_speed(2.)
            .swimming(true)
            .build(),
        EntityState::builder().in_water(true).build(),
    ];
    let started = std::time::Instant::now();
    let mut frames = 0u32;
    for (i, state) in states.iter().enumerate() {
        for f in 0..120 {
            let mut main_hand = pick.clone();
            main_hand.stroke = (i % 2 == 0).then_some((f % 18) as f32 / 18.);
            let input = FrameInput::builder()
                .state(state)
                .main_hand(&main_hand)
                .off_hand(&empty)
                .dt(1. / 60.)
                .build();
            let pose = animator.update(&input);
            for bone in 0..pack.main.skeleton.bones.len() as u16 {
                let (t, r, s) = pose.local(&pack.main.skeleton, bone);
                assert!(
                    t.is_finite() && r.is_finite() && s.is_finite(),
                    "bone {bone}"
                );
            }
            assert!(animator.update_arm(&input).is_some());
            frames += 1;
        }
    }
    eprintln!("{:?} per frame", started.elapsed() / frames);
}

/// Idle animation swinging `Head2` by a second-order system following the turning speed.
const SWAY: &str = r#"{"idle":{"loop":true,"bones":{"Head2":{"rotation":
    ["ysm.second_order('hair', q.yaw_speed, 2, 0.3, 0)",0,0]}}}}"#;

/// A model's physics lags a change, swings past it and settles once the change stops.
#[test]
fn second_order_sways_and_settles() {
    let mut rig = Rig::new(SWAY);
    rig.run(0.5);
    near(rig.pitch("Head2"), 0.);
    rig.state.yaw_speed = 20.;
    rig.run(0.05);
    assert!(rig.pitch("Head2").abs() < 20., "{}", rig.pitch("Head2"));
    let mut swing = 0f32;
    for _ in 0..100 {
        rig.step(0.01);
        swing = swing.max(rig.pitch("Head2").abs());
    }
    assert!(swing > 20.5, "{swing}");
    rig.state.yaw_speed = 0.;
    rig.run(4.);
    near(rig.pitch("Head2"), 0.);
}

/// Running the first-person arms, whose animation samples the same system, between body
/// frames does not speed up the body's physics.
#[test]
fn arm_and_body_advance_separately() {
    let arm = r#"{"parallel0":{"loop":true,"bones":{"RightArm":{"rotation":
        ["ysm.second_order('hair', q.yaw_speed, 2, 0.3, 0)",0,0]}}}}"#;
    let mut body = Rig::new(SWAY);
    let pack = pack_with_arm(SWAY, Some(arm), &[]);
    let mut both = Rig {
        animator: Animator::new(Arc::clone(&pack), 1),
        pack,
        ..Rig::new(SWAY)
    };
    // Rest first, then turn, so the systems have something to follow.
    for i in 0..30 {
        if i == 5 {
            body.state.yaw_speed = 20.;
            both.state.yaw_speed = 20.;
        }
        body.step(0.01);
        both.step(0.01);
        let input = FrameInput::builder()
            .state(&both.state)
            .main_hand(&both.main_hand)
            .off_hand(&both.off_hand)
            .dt(0.01)
            .build();
        assert!(both.animator.update_arm(&input).is_some());
    }
    assert_eq!(body.bone("Head2"), both.bone("Head2"));
}

/// Animations for the extra-animation tests: `idle` turns `Head` 10°, `extra0` loops at
/// 40° and `extra1` holds 40° for 0.3 s once.
fn extras() -> String {
    format!(
        r#"{{"idle":{},"extra0":{},
        "extra1":{{"animation_length":0.3,"bones":{{"Head":{{"rotation":[40,0,0]}}}}}}}}"#,
        hold("Head", 10.),
        hold("Head", 40.)
    )
}

impl Rig {
    /// Moves along the ground at `speed`.
    fn walk(&mut self, speed: f32) {
        self.state.ground_speed = speed;
    }
}

/// An extra animation takes the main animation's place.
#[test]
fn extra_replaces_the_main_animation() {
    let mut rig = Rig::new(&extras());
    rig.run(0.3);
    near(rig.pitch("Head"), 10.);
    assert!(rig.animator.play_extra("extra0"));
    rig.run(0.5);
    near(rig.pitch("Head"), 40.);
    assert_eq!(rig.animator.extra_playing(), Some("extra0"));
}

/// A play-once extra animation ends and the main animation comes back.
#[test]
fn once_extra_returns_to_main() {
    let mut rig = Rig::new(&extras());
    assert!(rig.animator.play_extra("extra1"));
    rig.run(0.2);
    assert_eq!(rig.animator.extra_playing(), Some("extra1"));
    rig.run(1.);
    assert_eq!(rig.animator.extra_playing(), None);
    near(rig.pitch("Head"), 10.);
}

/// A delayed observer samples the same looping keyframes and skips an expired one-shot.
#[test]
fn remote_extra_seeks_to_the_authoritative_phase() {
    let animations = r#"{"extra0":{"loop":true,"animation_length":1,"bones":{"Head":{"rotation":{"0.0":[0,0,0],"1.0":[60,0,0]}}}}}"#;
    let mut first = Rig::new(animations);
    let mut late = Rig::new(animations);
    assert!(first.animator.play_extra("extra0"));
    first.run(1.75);
    late.animator.play_extra_at("extra0", 1.75);
    first.step(0.);
    late.step(0.);
    assert!((first.pitch("Head") - late.pitch("Head")).abs() < 1.);
    assert!(late.pitch("Head").abs() > 10.);
    let mut once = Rig::new(&extras());
    once.animator.play_extra_at("extra1", 4.);
    once.step(0.);
    assert_eq!(once.animator.extra_playing(), None);
}

/// Moving stops an extra animation unless it is locked.
#[test]
fn movement_interrupts_unless_locked() {
    let mut rig = Rig::new(&extras());
    rig.animator.play_extra("extra0");
    rig.run(0.1);
    rig.walk(3.);
    rig.step(0.01);
    assert_eq!(rig.animator.extra_playing(), None);

    rig.walk(0.);
    rig.locked = true;
    rig.animator.play_extra("extra0");
    rig.walk(3.);
    rig.run(0.5);
    assert_eq!(rig.animator.extra_playing(), Some("extra0"));
    near(rig.pitch("Head"), 40.);
}

/// Stopping ends the extra animation; unknown names do not play.
#[test]
fn stop_and_unknown() {
    let mut rig = Rig::new(&extras());
    rig.animator.play_extra("extra0");
    rig.run(0.1);
    rig.animator.stop_extra();
    assert_eq!(rig.animator.extra_playing(), None);
    rig.run(0.5);
    near(rig.pitch("Head"), 10.);
    assert!(!rig.animator.play_extra("nope"));
    assert_eq!(rig.animator.extra_playing(), None);
}

/// Model variables are read, written and scripted by name, case-insensitively.
#[test]
fn variables_by_name() {
    let mut rig = Rig::new(
        r#"{"idle":{"loop":true,"bones":{"Head":{"rotation":["v.a * 10",0,0]}}}}"#,
    );
    rig.animator.set_variable("v.A", 2.);
    rig.run(0.1);
    near(rig.pitch("Head"), 20.);
    assert_eq!(rig.animator.variable("v.a"), Some(2.));
    assert_eq!(rig.animator.variable("v.unused"), None);
    rig.animator.set_variable("v.unused", 1.);
    let mut layout = rig.pack.layout.clone();
    let program =
        Program::compile("v.a = 3;", &mut layout, &mut Default::default())
            .expect("compiles");
    rig.animator.run(&program);
    assert_eq!(rig.animator.variable("v.a"), Some(3.));
}

/// `ysm.bone_rot`, `bone_pos` and `bone_scale` read the previous frame's pose in the units
/// keyframes use, and missing bones read zero or nothing.
#[test]
fn bone_queries_read_the_previous_pose() {
    let mut rig = Rig::new(
        r#"{"idle":{"loop":true,"bones":{
            "Head":{"rotation":[30,0,0],"position":[0,2,0],"scale":[1.5,1.5,1.5]},
            "Body":{"rotation":["ysm.bone_rot('head').x",0,0]},
            "RightArm":{"rotation":["-ysm.bone_pos('Head').y * 10",0,0]},
            "Head2":{"rotation":["ysm.bone_scale('Head').x * 10 + ysm.bone_rot('Nope').x",0,0]}}}}"#,
    );
    rig.step(0.01);
    near(rig.pitch("Body"), 0.);
    rig.run(0.1);
    near(rig.pitch("Body"), 30.);
    near(rig.pitch("RightArm"), -20.);
    near(rig.pitch("Head2"), 15.);
}

/// The arms' programs read the arm model's pose, not the body's.
#[test]
fn arm_bone_queries_read_the_arm_pose() {
    let pack = pack_with_arm(
        &format!(r#"{{"idle":{}}}"#, hold("Head", 30.)),
        Some(
            r#"{"parallel0":{"loop":true,"bones":{"RightArm":{"rotation":["ysm.bone_rot('Head').x + 5",0,0]}}}}"#,
        ),
        &[],
    );
    let mut animator = Animator::new(Arc::clone(&pack), 1);
    let (state, hand) = (
        EntityState::builder().on_ground(true).build(),
        HandInput::default(),
    );
    let input = FrameInput::builder()
        .state(&state)
        .main_hand(&hand)
        .off_hand(&hand)
        .dt(0.01)
        .build();
    for _ in 0..10 {
        animator.update(&input);
        animator.update_arm(&input);
    }
    let arm = &pack.arm.as_ref().expect("an arm model").skeleton;
    let bone = arm.find("RightArm").expect("the arm bone");
    let pose = animator.update_arm(&input).expect("an arm pose");
    // The arm skeleton has no `Head`, so the query reads a missing bone: 0 + 5.
    near(-pose.bone(bone).rotation.x.to_degrees(), 5.);
}

/// `ysm.texture_name` follows the texture set on the animator.
#[test]
fn texture_name_follows_the_shown_texture() {
    let mut rig = Rig::new(
        r#"{"idle":{"loop":true,"bones":{"Head":{"rotation":["ysm.texture_name == 'pink' ? 20 : 10",0,0]}}}}"#,
    );
    rig.run(0.1);
    near(rig.pitch("Head"), 10.);
    rig.animator.set_texture("pink");
    assert_eq!(rig.animator.texture(), "pink");
    rig.run(0.1);
    near(rig.pitch("Head"), 20.);
}

/// Controller names map to slots exactly as YSM matches them, and slots sort in run order.
#[test]
fn slot_names_and_order() {
    use voxel_ysm::controller::slot::{Group, SlotKey};
    let key = |name: &str| SlotKey::parse(name).map(|k| (k.group, k.name));
    assert_eq!(
        key("player.post_main"),
        Some((Group::PostMain, "post_main".into()))
    );
    assert_eq!(
        key("player.post_main_car_hood"),
        Some((Group::PostMain, "post_main_car_hood".into()))
    );
    assert_eq!(
        key("player.parallel_5"),
        Some((Group::Parallel, "parallel_5".into()))
    );
    assert_eq!(key("player.main"), Some((Group::Main, "main".into())));
    for ignored in [
        "#player.post_main2",
        "player.post_main2",
        "controller.animation.player.parallel_0",
        "player.walk",
        "player.post_main.sub",
    ] {
        assert_eq!(key(ignored), None, "{ignored}");
    }
    assert_eq!(
        SlotKey::of_event("player_ctrl_pre_main").map(|k| k.group),
        Some(Group::PreMain)
    );
    let mut keys: Vec<_> = [
        "player.parallel_1",
        "player.post_main_b",
        "player.main",
        "player.post_main_a",
        "player.pre_parallel_0",
    ]
    .into_iter()
    .filter_map(SlotKey::parse)
    .collect();
    keys.sort();
    let names: Vec<_> = keys.iter().map(|k| k.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "pre_parallel_0",
            "main",
            "post_main_a",
            "post_main_b",
            "parallel_1"
        ]
    );
}

/// A Bedrock controller of `states` for slot `slot`, starting in `default`.
fn controller(slot: &str, states: &str) -> String {
    format!(r#"{{"player.{slot}":{{"states":{states}}}}}"#)
}

/// A post_main controller walks between states in declared order and plays each state's
/// animations over what main wrote.
#[test]
fn bedrock_states_follow_transitions() {
    let animations = format!(
        r#"{{"idle":{},"lean":{}}}"#,
        hold("Head", 10.),
        hold("Head", 30.)
    );
    let states = r#"{"default":{"transitions":[{"moving":"q.ground_speed > 1"}]},
        "moving":{"animations":["lean"],"transitions":[{"default":"q.ground_speed < 1"}]}}"#;
    let mut rig = Rig::with_controllers(
        &animations,
        &controller("post_main", states),
        &[],
        None,
    );
    rig.run(0.3);
    near(rig.pitch("Head"), 10.);
    rig.walk(3.);
    rig.run(0.5);
    near(rig.pitch("Head"), 30.);
    rig.walk(0.);
    rig.run(0.5);
    near(rig.pitch("Head"), 10.);
}

/// Leaving a state runs its on_exit before the next state's on_entry.
#[test]
fn bedrock_entry_and_exit_order() {
    let animations = format!(r#"{{"idle":{}}}"#, hold("Head", 10.));
    let states = r#"{"default":{"on_exit":["v.log = v.log * 10 + 1;"],"transitions":[{"b":"1"}]},
        "b":{"animations":["idle"],"on_entry":["v.log = v.log * 10 + 2;"]}}"#;
    let mut rig = Rig::with_controllers(
        &animations,
        &controller("post_main", states),
        &[],
        None,
    );
    rig.step(0.01);
    assert_eq!(rig.animator.variable("v.log"), Some(12.));
}

/// Empty states that lead back to one already passed stop before repeating it.
#[test]
fn empty_state_cycle_stops() {
    let animations = format!(r#"{{"idle":{}}}"#, hold("Head", 10.));
    let states = r#"{"default":{"on_entry":["v.a = v.a + 1;"],"transitions":[{"b":"1"}]},
        "b":{"on_entry":["v.b = v.b + 1;"],"transitions":[{"default":"1"}]}}"#;
    let mut rig = Rig::with_controllers(
        &animations,
        &controller("post_main", states),
        &[],
        None,
    );
    rig.step(0.01);
    assert_eq!(rig.animator.variable("v.a"), Some(1.));
    assert_eq!(rig.animator.variable("v.b"), Some(1.));
}

/// A false condition mutes its animation without stopping its clock.
#[test]
fn false_condition_mutes() {
    let animations = format!(
        r#"{{"idle":{},"turn":{{"loop":"hold_on_last_frame","animation_length":1,
        "bones":{{"Head":{{"rotation":{{"0.0":[0,0,0],"1.0":[90,0,0]}}}}}}}}}}"#,
        hold("Head", 10.)
    );
    let states = r#"{"default":{"animations":[{"turn":"v.on"}]}}"#;
    let mut rig = Rig::with_controllers(
        &animations,
        &controller("post_main", states),
        &[],
        None,
    );
    rig.run(0.5);
    near(rig.pitch("Head"), 10.);
    rig.animator.set_variable("v.on", 1.);
    rig.step(0.);
    near(rig.pitch("Head"), 45.);
}

/// Invalid explicit conditions stay muted; an invalid transition cannot hide later valid targets.
#[test]
fn malformed_conditions_do_not_enable_playback_or_mask_siblings() {
    let animations = format!(
        r#"{{"good":{},"broken":{}}}"#,
        hold("Head", 20.),
        hold("Head", 80.)
    );
    let states = r#"{
        "default":{"transitions":[{"bad":{}},{"later":true,"other":1}]},
        "bad":{"on_entry":["v.bad = 1;"]},
        "other":{"on_entry":["v.other = 1;"]},
        "later":{"animations":["broken"],"animations":[{"broken":"("},{"broken":[]},null,"good"],
                 "on_entry":[7,"v.entered = 1;"]}}"#;
    let (mut rig, diagnostics) = Rig::load_controllers(
        &animations,
        &controller("post_main", states),
        &[],
        None,
    );
    assert_eq!(
        diagnostics.controllers.len(),
        3,
        "{:?}",
        diagnostics.controllers
    );
    assert!(diagnostics.controllers.iter().any(|reason| {
        reason.contains("state later")
            && reason.contains("expected")
            && reason.contains('(')
    }));
    rig.run(0.4);
    near(rig.pitch("Head"), 20.);
    assert_eq!(rig.animator.variable("v.entered"), Some(1.));
    assert_ne!(rig.animator.variable("v.bad"), Some(1.));
    assert_ne!(rig.animator.variable("v.other"), Some(1.));
}

/// Wrong container shapes do not consume neighbouring fields; mixed lists keep valid entries in order.
#[test]
fn streamed_state_arrays_keep_valid_siblings_in_order() {
    let animations = format!(r#"{{"tilt":{}}}"#, hold("Head", 40.));
    let states = r#"{
        "default":{"animations":{"unexpected":[{"nested":"tilt"}]},
                   "on_entry":{"unexpected":[]}, "on_entry":[null,"v.order = 1;"],
                   "on_exit":[{},"v.order = v.order * 10 + 2;"],
                   "transitions":[false,[{}],{"next":true}]},
        "next":{"transitions":{"bad":true},"on_exit":"ignored",
                "animations":[["invalid"],"tilt"],
                "on_entry":[false,"v.order = v.order * 10 + 3;"]},
        "bad":{"on_entry":["v.order = 999;"]}
    }"#;
    let mut rig = Rig::with_controllers(
        &animations,
        &controller("post_main", states),
        &[],
        None,
    );
    rig.run(0.4);
    assert_eq!(rig.animator.variable("v.order"), Some(123.));
    near(rig.pitch("Head"), 40.);
}

/// Animations of one state add where they overlap; a bone only one of them writes replaces
/// what the slots before wrote.
#[test]
fn state_animations_add() {
    let animations = format!(
        r#"{{"idle":{},"a":{},"b":{{"loop":true,"bones":{{"Head":{{"rotation":[20,0,0]}},
        "Head2":{{"rotation":[40,0,0]}}}}}}}}"#,
        r#"{"loop":true,"bones":{"Head":{"rotation":[5,0,0]},"Head2":{"rotation":[5,0,0]}}}"#,
        hold("Head", 10.)
    );
    let states = r#"{"default":{"animations":["a","b"]}}"#;
    let mut rig = Rig::with_controllers(
        &animations,
        &controller("post_main", states),
        &[],
        None,
    );
    rig.run(0.3);
    near(rig.pitch("Head"), 30.);
    near(rig.pitch("Head2"), 40.);
}

/// A keyframed blend_transition follows the old pose's weight; a number blends linearly;
/// none switches at once.
#[test]
fn blend_transition_curves() {
    let animations = format!(
        r#"{{"idle":{},"tilt":{}}}"#,
        hold("Head", 0.),
        hold("Head", 40.)
    );
    let at = |blend: &str| {
        let states = format!(
            r#"{{"default":{{"transitions":[{{"go":"v.go"}}]}},
            "go":{{"animations":["tilt"]{blend}}}}}"#
        );
        let mut rig = Rig::with_controllers(
            &animations,
            &controller("post_main", &states),
            &[],
            None,
        );
        rig.run(0.1);
        rig.animator.set_variable("v.go", 1.);
        rig.run(0.1);
        rig.pitch("Head")
    };
    near(
        at(r#","blend_transition":{"0.0":1,"0.1":0.5,"0.2":0}"#),
        20.,
    );
    // One finite point cannot define a curve; invalid time keys must not prolong a blend.
    near(at(r#","blend_transition":{"0.0":1,"inf":0,"NaN":0}"#), 40.);
    near(at(r#","blend_transition":0.2"#), 20.);
    near(at(""), 40.);
}

/// ysm-builtin hands the slot to the built-in main; ysm-entry runs a child controller.
#[test]
fn builtin_and_entry_states() {
    let animations = format!(
        r#"{{"idle":{},"child":{}}}"#,
        hold("Head", 10.),
        hold("Head", 50.)
    );
    let controllers = r#"{"player.main":{"initial_state":"ysm-builtin","states":{
            "ysm-builtin":{"transitions":[{"ysm-entry-sub":"v.sub"}]},
            "ysm-entry-sub":{"transitions":[{"ysm-builtin":"!v.sub"}]}}},
        "player.main.sub":{"states":{"default":{"animations":["child"]}}}}"#;
    let mut rig = Rig::with_controllers(&animations, controllers, &[], None);
    rig.run(0.3);
    near(rig.pitch("Head"), 10.);
    rig.animator.set_variable("v.sub", 1.);
    rig.run(0.3);
    near(rig.pitch("Head"), 50.);
}

/// all_animations_finished turns true once the state's animations have played through.
#[test]
fn animations_finished_queries() {
    let animations = format!(
        r#"{{"idle":{},"flick":{{"animation_length":0.2,"bones":{{"Head":{{"rotation":[30,0,0]}}}}}},
        "after":{}}}"#,
        hold("Head", 10.),
        hold("Head", 60.)
    );
    let states = r#"{"default":{"animations":["flick"],
            "transitions":[{"after":"q.all_animations_finished"}]},
        "after":{"animations":["after"]}}"#;
    let mut rig = Rig::with_controllers(
        &animations,
        &controller("post_main", states),
        &[],
        None,
    );
    rig.step(0.01);
    near(rig.pitch("Head"), 30.);
    rig.run(0.35);
    near(rig.pitch("Head"), 60.);
}

/// A controller may play an animation the model only has from the built-in model.
#[test]
fn bedrock_plays_completed_animations() {
    let animations = format!(r#"{{"idle":{}}}"#, hold("Head", 10.));
    let fallback = Fallback {
        body: vec![(
            "fb.animation.json".to_owned(),
            format!(
                r#"{{"format_version":"1.8.0","animations":{{"walk_slow":{}}}}}"#,
                hold("Head", 35.)
            )
            .into_bytes(),
        )],
        ..Fallback::default()
    };
    let states = r#"{"default":{"animations":["walk_slow"]}}"#;
    let mut rig = Rig::with_controllers(
        &animations,
        &controller("post_main", states),
        &[],
        Some(&fallback),
    );
    rig.run(0.3);
    near(rig.pitch("Head"), 35.);
}

/// The roulette's extra animation still stands in for a main slot a controller drives.
#[test]
fn extra_plays_over_a_main_controller() {
    let animations = format!(
        r#"{{"idle":{},"extra1":{}}}"#,
        hold("Head", 10.),
        hold("Head", 50.)
    );
    let states = r#"{"default":{"animations":["idle"]}}"#;
    let mut rig = Rig::with_controllers(
        &animations,
        &controller("main", states),
        &[],
        None,
    );
    rig.run(0.3);
    near(rig.pitch("Head"), 10.);
    assert!(rig.animator.play_extra("extra1"));
    rig.run(0.3);
    near(rig.pitch("Head"), 50.);
}

/// A ramp turning `Head` from 0 to 90 degrees over a second, then holding.
fn ramp() -> &'static str {
    r#"{"loop":"hold_on_last_frame","animation_length":1,
        "bones":{"Head":{"rotation":{"0.0":[0,0,0],"1.0":[90,0,0]}}}}"#
}

/// A rig whose `functions/f@player_ctrl_<slot>.molang` is `source`.
fn coded(animations: &str, slot: &str, source: &str) -> Rig {
    let path = format!("functions/f@player_ctrl_{slot}.molang");
    Rig::with_controllers(animations, "{}", &[(path.as_str(), source)], None)
}

/// Every subscriber runs in filename order, before controllers and after the wearer's settings are restored.
#[test]
fn lifecycle_runs_once_per_wear_and_before_each_animation_update() {
    let functions = [
        ("functions/z@player_init.molang", "v.n = v.n + 1;"),
        ("functions/b@player_update.molang", "v.n = v.n + 1;"),
        (
            "functions/a@player_update.molang",
            "v.n = v.n * 2; return 3;",
        ),
        (
            "functions/a@PLAYER_INIT.molang",
            "v.n = v.roaming.saved; v.starts = v.starts + 1; v.skin = ysm.texture_name == 'blue'; return 3;",
        ),
        (
            "functions/main@player_ctrl_post_main.molang",
            "v.seen = v.n;",
        ),
    ];
    let mut rig = Rig::with_controllers("{}", "{}", &functions, None);
    rig.animator.set_variable("v.roaming.saved", 4.);
    rig.animator.set_texture("blue");
    rig.step(0.02);
    assert_eq!(rig.animator.variable("v.skin"), Some(1.));
    assert_eq!(rig.animator.variable("v.starts"), Some(1.));
    assert_eq!(rig.animator.variable("v.seen"), Some(11.));
    rig.step(0.02);
    assert_eq!(rig.animator.variable("v.starts"), Some(1.));
    assert_eq!(rig.animator.variable("v.seen"), Some(23.));

    let mut worn_again = Rig::of(Arc::clone(&rig.pack));
    worn_again.step(0.02);
    assert_eq!(worn_again.animator.variable("v.starts"), Some(1.));
    assert_eq!(worn_again.animator.variable("v.skin"), Some(0.));
    assert_eq!(worn_again.animator.variable("v.seen"), Some(3.));
}

/// An init subscriber cannot change RNG or audio priority between the two first-person poses.
#[test]
fn first_person_order_is_independent_of_subscribers() {
    use voxel_ysm::sound::SoundAction;

    let body = r#"{"parallel0":{"timeline":{"0":"v.roll = math.random(1,100); ysm.play_sound(1,'body',2);"}}}"#;
    let arm = r#"{"parallel0":{"timeline":{"0":"v.roll = math.random(1,100); ysm.play_sound(1,'arm',2);"}}}"#;
    let state = EntityState::builder().first_person(true).build();
    let hand = HandInput::default();
    let frame = FrameInput::builder()
        .state(&state)
        .main_hand(&hand)
        .off_hand(&hand)
        .dt(0.01)
        .build();
    let sample = |scripts: &[(&str, &str)]| {
        let mut animator =
            Animator::new(pack_with_arm(body, Some(arm), scripts), 1);
        animator.enable_sounds();
        animator.update_player(&frame);
        let names: Vec<_> = animator
            .drain_sounds()
            .map(|event| {
                let SoundAction::Play(play) = event.action else {
                    panic!("expected play")
                };
                play.name
            })
            .collect();
        (animator.variable("v.roll").unwrap(), names)
    };
    let (roll, sounds) = sample(&[]);
    assert_eq!(sounds, [Arc::from("arm"), Arc::from("body")]);
    assert_eq!(
        sample(&[("functions/a@player_init.molang", "return 0;")]),
        (roll, sounds)
    );
    let (_, sounds) = sample(&[(
        "functions/a@player_update.molang",
        "ysm.play_sound(2,'event',2);",
    )]);
    assert_eq!(
        sounds,
        [Arc::from("event"), Arc::from("arm"), Arc::from("body")]
    );
}

/// Controllers, arm timelines and config actions share roaming writes without sharing private variables.
#[test]
fn roaming_storage_is_authoritative_for_both_poses() {
    let arm = r#"{"parallel0":{"loop":true,"timeline":{"0":"r.n = r.n + 1; v.private = 10;"},
        "bones":{"RightArm":{"rotation":["r.n + v.private",0,0]}}}}"#;
    let scripts = [
        ("functions/a@player_init.molang", "r.n = 1; v.private = 90;"),
        (
            "functions/post@player_ctrl_post_main.molang",
            "r.n = r.n + 1;",
        ),
    ];
    let pack = pack_with_arm("{}", Some(arm), &scripts);
    let config = Program::compile(
        "r.n = r.n + 5; v.private = v.private + r.n;",
        &mut pack.layout.clone(),
        &mut Default::default(),
    )
    .unwrap();
    let bone = pack
        .arm
        .as_ref()
        .unwrap()
        .skeleton
        .find("RightArm")
        .unwrap();
    let mut animator = Animator::new(pack, 1);
    let state = EntityState::builder().first_person(true).build();
    let hand = HandInput::default();
    let input = FrameInput::builder()
        .state(&state)
        .main_hand(&hand)
        .off_hand(&hand)
        .dt(0.01)
        .build();
    animator.update_player(&input);
    assert_eq!(animator.variable("v.roaming.n"), Some(3.));
    assert_eq!(animator.variable("v.private"), Some(90.));
    near(
        -animator
            .arm_pose()
            .unwrap()
            .bone(bone)
            .rotation
            .x
            .to_degrees(),
        13.,
    );
    animator.run(&config);
    assert_eq!(animator.variable("v.roaming.n"), Some(8.));
    animator.update_player(&input);
    assert_eq!(animator.variable("v.private"), Some(98.));
    near(
        -animator
            .arm_pose()
            .unwrap()
            .bone(bone)
            .rotation
            .x
            .to_degrees(),
        27.,
    );
}

/// A render clock can keep ticking while simulation is paused; headless callers default to their step.
#[test]
fn events_use_render_time_and_isolate_temporary_slots() {
    let scripts = [
        (
            "functions/a@player_update.molang",
            "t.scratch = 99; return t.scratch;",
        ),
        (
            "functions/b@player_update.molang",
            "v.previous = t.scratch ?? 7; v.fps = ysm.fps;",
        ),
    ];
    let mut rig = Rig::with_controllers("{}", "{}", &scripts, None);
    rig.step(1. / 60.);
    near(rig.animator.variable("v.fps").unwrap(), 60.);
    for (dt, expected) in [(1. / 120., 120.), (0., 0.), (f32::NAN, 0.)] {
        let frame = FrameInput::builder()
            .state(&rig.state)
            .main_hand(&rig.main_hand)
            .off_hand(&rig.off_hand)
            .dt(0.)
            .render_dt(dt)
            .build();
        rig.animator.update(&frame);
        near(rig.animator.variable("v.fps").unwrap(), expected);
        assert_eq!(rig.animator.variable("v.previous"), Some(7.));
    }
}

/// The installed wedding model updates wheel rotation with the actual frame duration and both init scripts.
#[test]
#[ignore = "requires YSM_WEDDING_MODEL pointing to the flower wedding model"]
fn wedding_model_lifecycle() {
    let dir =
        std::env::var_os("YSM_WEDDING_MODEL").expect("set YSM_WEDDING_MODEL");
    let (pack, _) = Pack::read_dir(std::path::Path::new(&dir)).expect("model");
    assert_eq!(pack.controllers.events.init.len(), 2);
    assert_eq!(pack.controllers.events.update.len(), 1);
    let pack = Arc::new(pack);
    for _ in 0..2 {
        let mut rig = Rig::of(Arc::clone(&pack));
        // The blink controller counts down a positive timer; its init script first resets this sentinel.
        rig.animator.set_variable("v.blinkTickLeft", 9000.);
        rig.walk(2.);
        for (dt, expected) in [(0., 0.), (1. / 60., -2.), (1. / 30., -6.)] {
            rig.state.delta_time = dt;
            rig.step(dt);
            near(
                rig.animator.variable("v.roaming.wheelRocate").unwrap(),
                expected,
            );
        }
        assert!(
            (0. ..=2000.)
                .contains(&rig.animator.variable("v.blinkTickLeft").unwrap())
        );
    }
}

/// A function controller's return code plays, stops, pauses or hands the slot on.
#[test]
fn coded_controller_returns() {
    let animations = format!(
        r#"{{"idle":{},"lean":{}}}"#,
        hold("Head", 10.),
        hold("Head", 40.)
    );
    let mut rig = coded(
        &animations,
        "post_main",
        "ctrl.set_animation('lean'); return v.code;",
    );
    let mut with = |code: f32, seconds: f32| {
        rig.animator.set_variable("v.code", code);
        rig.run(seconds);
        rig.pitch("Head")
    };
    near(with(2., 0.3), 40.);
    near(with(4., 0.01), 10.);
    near(with(2., 0.01), 40.);
    near(with(3., 0.3), 10.);
    near(with(5., 0.3), 10.);
}

/// Asking for the same animation every frame keeps it going; indicate_reload restarts it.
#[test]
fn coded_same_animation_keeps_playing() {
    let animations =
        format!(r#"{{"idle":{},"turn":{}}}"#, hold("Head", 0.), ramp());
    let source = "ctrl.set_beginning_transition_length(0); ctrl.set_animation('turn'); \
                  return ctrl.state_continue;";
    let mut rig = coded(&animations, "post_main", source);
    rig.run(0.5);
    near(rig.pitch("Head"), 45.);
    let reloading = format!("ctrl.indicate_reload(); {source}");
    let mut rig = coded(&animations, "post_main", &reloading);
    rig.run(0.5);
    assert!(rig.pitch("Head") < 2., "{}", rig.pitch("Head"));
}

/// The beginning transition length blends the next animation in.
#[test]
fn coded_transition_length() {
    let animations = format!(
        r#"{{"idle":{},"tilt":{}}}"#,
        hold("Head", 0.),
        hold("Head", 40.)
    );
    let mut rig = coded(
        &animations,
        "post_main",
        "ctrl.set_beginning_transition_length(0.2); ctrl.set_animation('tilt'); \
         return ctrl.state_continue;",
    );
    rig.run(0.1);
    near(rig.pitch("Head"), 20.);
}

/// Controller actions outside a controller's own program change nothing.
#[test]
fn actions_outside_a_slot_do_nothing() {
    let mut rig = Rig::new(
        r#"{"idle":{"loop":true,"timeline":{"0.0":"ctrl.set_animation('lean');"},
            "bones":{"Head":{"rotation":[10,0,0]}}},
            "lean":{"loop":true,"bones":{"Head":{"rotation":[40,0,0]}}}}"#,
    );
    rig.run(0.3);
    near(rig.pitch("Head"), 10.);
}

/// A model whose walk is empty walks through its pre_main function.
#[test]
fn coded_walk_replaces_empty_walk() {
    let animations = format!(
        r#"{{"idle":{},"walk":{{"loop":true}},"real_walk":{}}}"#,
        hold("RightArm", 0.),
        hold("RightArm", 25.)
    );
    let mut rig = coded(
        &animations,
        "pre_main",
        "ctrl.walk ? { ctrl.set_animation('real_walk'); return ctrl.state_continue; };",
    );
    rig.walk(3.);
    rig.run(0.3);
    near(rig.pitch("RightArm"), 25.);
    rig.walk(0.);
    rig.run(0.3);
    near(rig.pitch("RightArm"), 0.);
}

/// blend_weight scales an animation's output toward zero.
#[test]
fn blend_weight_scales_output() {
    let mut rig = Rig::new(
        r#"{"idle":{"loop":true,"blend_weight":"v.w","bones":{"Head":{"rotation":[40,0,0]}}},
            "parallel0":{"loop":true,"blend_weight":0.25,
                "bones":{"Head2":{"rotation":[40,0,0]}}}}"#,
    );
    rig.animator.set_variable("v.w", 0.5);
    rig.run(0.3);
    near(rig.pitch("Head"), 20.);
    near(rig.pitch("Head2"), 10.);
    rig.animator.set_variable("v.w", 0.);
    rig.run(0.1);
    near(rig.pitch("Head"), 0.);
}

/// Two animations of a state blending in on one bone count the pose they left once.
#[test]
fn state_blend_counts_the_old_pose_once() {
    let animations = format!(
        r#"{{"idle":{},"a":{},"b":{}}}"#,
        hold("Head", 10.),
        hold("Head", 10.),
        hold("Head", 20.)
    );
    let states = r#"{"default":{"transitions":[{"go":"v.go"}]},
        "go":{"animations":["a","b"],"blend_transition":0.2}}"#;
    let mut rig = Rig::with_controllers(
        &animations,
        &controller("post_main", states),
        &[],
        None,
    );
    rig.run(0.1);
    rig.animator.set_variable("v.go", 1.);
    rig.run(0.1);
    near(rig.pitch("Head"), 20.);
    rig.run(0.3);
    near(rig.pitch("Head"), 30.);
}

/// A ysm-builtin state's blend applies when it hands over, not to every later change of
/// the built-in animation.
#[test]
fn builtin_state_blends_only_its_handover() {
    let animations = format!(
        r#"{{"idle":{},"walk":{}}}"#,
        hold("Head", 0.),
        hold("Head", 40.)
    );
    let controllers = r#"{"player.main":{"initial_state":"ysm-builtin","states":{
        "ysm-builtin":{}}}}"#;
    let mut rig = Rig::with_controllers(&animations, controllers, &[], None);
    rig.run(0.3);
    rig.walk(3.);
    rig.run(0.05);
    near(rig.pitch("Head"), 20.);
}

/// A function driving a parallel slot replaces what is below instead of adding to it.
#[test]
fn coded_parallel_overrides() {
    let animations = format!(
        r#"{{"idle":{},"parallel0":{},"lean":{}}}"#,
        hold("Head", 5.),
        hold("Head2", 10.),
        hold("Head", 40.)
    );
    let mut rig = coded(
        &animations,
        "parallel_0",
        "ctrl.set_beginning_transition_length(0); ctrl.set_animation('lean'); \
         return ctrl.state_continue;",
    );
    rig.run(0.3);
    near(rig.pitch("Head"), 40.);
}

/// The roulette's extra animation replaces a controller-driven main slot outright.
#[test]
fn extra_replaces_a_main_controller() {
    let animations = format!(
        r#"{{"idle":{},"pose":{{"loop":true,"bones":{{"Head":{{"rotation":[10,0,0]}},
        "Head2":{{"rotation":[30,0,0]}}}}}},"extra1":{}}}"#,
        hold("Head", 0.),
        hold("Head", 50.)
    );
    let states = r#"{"default":{"animations":["pose"]}}"#;
    let mut rig = Rig::with_controllers(
        &animations,
        &controller("main", states),
        &[],
        None,
    );
    rig.run(0.3);
    near(rig.pitch("Head2"), 30.);
    assert!(rig.animator.play_extra("extra1"));
    rig.run(0.3);
    near(rig.pitch("Head"), 50.);
    near(rig.pitch("Head2"), 0.);
}

/// A keyframe fires exactly once per iteration, preserves effect order, and expires when the loop wraps.
#[test]
fn animation_sound_keyframes_follow_the_animation_clock() {
    use voxel_ysm::sound::SoundAction;

    let mut rig = Rig::new(
        r#"{"parallel0":{"loop":true,"animation_length":0.5,"sound_effects":{
        "0":[{"effect":"开始 A"},{"effect":"B"}],"0.25":{"effect":"Mid"}
    }}}"#,
    );
    rig.animator.enable_sounds();
    let mut heard = Vec::new();
    for _ in 0..100 {
        rig.step(0.01);
        for event in rig.animator.drain_sounds() {
            let SoundAction::Play(play) = event.action else {
                panic!("expected playback")
            };
            heard.push((play.name, event.scope));
        }
        if heard.len() >= 5 {
            break;
        }
    }
    assert_eq!(
        heard
            .iter()
            .map(|(name, _)| name.as_ref())
            .collect::<Vec<_>>(),
        ["开始 A", "B", "Mid", "开始 A", "B"]
    );
    assert!(heard[..3].iter().all(|(_, scope)| !scope.active()));
    assert!(heard[3..].iter().all(|(_, scope)| scope.active()));
}

/// Controller entry scripts run before declared effects; only global sounds outlive the state.
#[test]
fn controller_sounds_have_state_and_avatar_lifetimes() {
    use voxel_ysm::sound::{SoundAction, SoundId};

    let states = r#"{"default":{
        "on_entry":["ysm.play_sound('voice','Loop',7,0.5,1.5);"],
        "sound_effects":[{"effect":"Entry"}],
        "transitions":[{"moving":"q.ground_speed > 1"}]},
        "moving":{"on_entry":["ysm.stop_sound('voice',1);","ysm.stop_all_sounds;"]}}"#;
    let mut rig = Rig::with_controllers(
        "{}",
        &controller("post_main", states),
        &[],
        None,
    );
    rig.animator.enable_sounds();
    rig.step(0.01);
    let events: Vec<_> = rig.animator.drain_sounds().collect();
    assert_eq!(events.len(), 2);
    let SoundAction::Play(play) = &events[0].action else {
        panic!("expected global loop")
    };
    assert!(play.looping && play.restart && play.name.as_ref() == "Loop");
    assert_eq!(play.id, SoundId::Name("voice".into()));
    assert_eq!((play.volume, play.pitch), (0.5, 1.5));
    assert!(
        matches!(&events[1].action, SoundAction::Play(p) if p.name.as_ref() == "Entry")
    );
    assert!(events[1].scope.active());
    rig.walk(3.);
    rig.step(0.01);
    assert!(events[0].scope.active());
    assert!(!events[1].scope.active());
    let stops: Vec<_> = rig.animator.drain_sounds().collect();
    assert_eq!(stops.len(), 2);
    assert!(
        matches!(&stops[0].action, SoundAction::Stop(SoundId::Name(id)) if id.as_ref() == "voice")
    );
    assert_eq!(stops[0].scope, events[0].scope);
    assert!(matches!(&stops[1].action, SoundAction::StopAll));
}

/// Selecting a new animation expires earlier local script sounds and keeps later ones in that iteration.
#[test]
fn coded_sound_scope_follows_set_animation() {
    let mut rig = coded(
        r#"{"move":{"loop":true,"animation_length":1}}"#,
        "post_main",
        "ysm.play_sound(1,'before'); ctrl.set_animation('move'); ysm.play_sound(2,'after'); return ctrl.state_continue;",
    );
    rig.animator.enable_sounds();
    rig.step(0.01);
    let events: Vec<_> = rig.animator.drain_sounds().collect();
    let [before, after] = events.as_slice() else {
        panic!("expected two script sounds")
    };
    assert!(!before.scope.active() && after.scope.active());
    rig.step(0.01);
    assert!(
        rig.animator
            .drain_sounds()
            .all(|event| event.scope == after.scope)
    );
}

/// Resetting an idle script ends its old sounds and establishes a fresh context for later calls.
#[test]
fn coded_reset_without_an_animation_renews_the_sound_context() {
    let mut rig = coded(
        "{}",
        "post_main",
        "ysm.play_sound(1,'before'); ctrl.reset(); ysm.play_sound(2,'after'); return ctrl.state_continue;",
    );
    rig.animator.enable_sounds();
    rig.step(0.01);
    let events: Vec<_> = rig.animator.drain_sounds().collect();
    let [before, after] = events.as_slice() else {
        panic!("expected two script sounds")
    };
    assert!(!before.scope.active() && after.scope.active());
    rig.step(0.01);
    assert!(!after.scope.active());
}

/// A sound-only controller can return to builtin animation selection while playing its local event.
#[test]
fn sound_only_controller_keeps_its_idle_context() {
    let mut rig = coded("{}", "parallel_6", "ysm.play_sound('horn','horn');");
    rig.animator.enable_sounds();
    rig.step(0.01);
    let events: Vec<_> = rig.animator.drain_sounds().collect();
    assert_eq!(events.len(), 1);
    assert!(
        events[0].scope.active(),
        "fallthrough expired its local horn before playback"
    );
    rig.step(0.01);
    assert_eq!(
        events[0].scope,
        rig.animator.drain_sounds().next().unwrap().scope
    );
}

/// Repeating an unchanged selection must not expire a sound already attached to the new animation.
#[test]
fn repeating_animation_selection_preserves_startup_sound() {
    let mut rig = coded(
        r#"{"move":{"loop":true,"animation_length":2}}"#,
        "post_main",
        "ctrl.set_animation('move'); ysm.play_sound(1,'start'); ctrl.set_animation('move'); return ctrl.state_continue;",
    );
    rig.animator.enable_sounds();
    rig.step(0.01);
    let events: Vec<_> = rig.animator.drain_sounds().collect();
    assert_eq!(events.len(), 1);
    assert!(
        events[0].scope.active(),
        "second identical selection cut off the startup effect"
    );
}

/// A conditionally disabled Bedrock animation advances time without firing its sound keys.
#[test]
fn muted_layer_advances_past_sound_keys() {
    use voxel_ysm::sound::SoundAction;

    let states = r#"{"default":{"animations":[{"bell_track":"v.enabled"}]}}"#;
    let animations = r#"{"bell_track":{"loop":true,"animation_length":2,
        "timeline":{"0.05":"v.crossed = 1; ysm.play_sound(1,'script');"},
        "sound_effects":{"0.05":{"effect":"early"},"0.30":{"effect":"late"}}}}"#;
    let mut rig = Rig::with_controllers(
        animations,
        &controller("post_main", states),
        &[],
        None,
    );
    rig.animator.enable_sounds();
    rig.run(0.2);
    assert_eq!(rig.animator.drain_sounds().count(), 0);
    assert_eq!(rig.animator.variable("v.crossed"), Some(1.));
    rig.animator.set_variable("v.enabled", 1.);
    rig.step(0.01);
    assert_eq!(rig.animator.drain_sounds().count(), 0, "no catch-up sound");
    rig.run(0.12);
    let events: Vec<_> = rig.animator.drain_sounds().collect();
    assert_eq!(events.len(), 1);
    assert!(
        matches!(&events[0].action, SoundAction::Play(p) if p.name.as_ref() == "late")
    );
    assert!(events[0].scope.active());
}

/// State transitions clear old voices, then run the exit and entry scripts under live playback ownership.
#[test]
fn exit_sound_survives_the_state_transition() {
    use voxel_ysm::sound::SoundAction;

    let states = r#"{"default":{"on_entry":["ysm.play_sound(1,'old');"],
        "on_exit":["ysm.play_sound(1,'leave');"],"transitions":[{"next":"v.next"}]},
        "next":{"on_entry":["ysm.play_sound(2,'enter');"],"transitions":[{"last":"v.last"}]},"last":{}}"#;
    let mut rig = Rig::with_controllers(
        "{}",
        &controller("post_main", states),
        &[],
        None,
    );
    rig.animator.enable_sounds();
    rig.step(0.01);
    let old = rig.animator.drain_sounds().next().unwrap();
    rig.animator.set_variable("v.next", 1.);
    rig.step(0.01);
    let events: Vec<_> = rig.animator.drain_sounds().collect();
    let [exit, entry] = events.as_slice() else {
        panic!("expected one exit sound followed by one entry sound");
    };
    assert!(
        matches!(&exit.action, SoundAction::Play(p) if p.name.as_ref() == "leave")
    );
    assert!(
        matches!(&entry.action, SoundAction::Play(p) if p.name.as_ref() == "enter")
    );
    assert!(!old.scope.active());
    assert!(exit.scope.active());
    assert_eq!(exit.scope, entry.scope);
    rig.animator.set_variable("v.last", 1.);
    rig.step(0.01);
    assert!(!exit.scope.active());
}
