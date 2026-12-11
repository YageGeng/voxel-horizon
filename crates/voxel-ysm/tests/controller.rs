//! YSM's built-in controller chain: what plays, how layers combine, and transitions.

use std::collections::HashMap;
use std::sync::Arc;

use glam::Vec3;
use voxel_ysm::controller::{Animator, FrameInput, HandInput};
use voxel_ysm::molang::Program;
use voxel_ysm::pack::{Manifest, Pack};
use voxel_ysm::{EntityState, MainState};

/// A pack whose skeleton is `Body`, `RightArm` and `Head` with child `Head2`, animated by
/// `animations` (the JSON object under `"animations"`).
fn pack(animations: &str) -> Arc<Pack> {
    pack_with_arm(animations, None)
}

/// [`pack`], plus first-person arms (a `RightArm` bone) animated by `arm_animations` when
/// given.
fn pack_with_arm(animations: &str, arm_animations: Option<&str>) -> Arc<Pack> {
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
        let pack = pack(animations);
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
        .category(Some("knap".to_owned()))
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
    let pack = pack_with_arm(SWAY, Some(arm));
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
