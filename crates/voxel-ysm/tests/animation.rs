//! Bedrock animation (format 1.8.0) parsing and sampling.

use std::collections::BTreeSet;

use glam::Vec3;
use voxel_ysm::animation::{
    Animation, AnimationSet, BadExpression, Channel, CompileCtx, LoopMode,
};
use voxel_ysm::geometry::{Bone, Skeleton};
use voxel_ysm::molang::{Env, VariableLayout, Variables};
use voxel_ysm::{EntityState, MainState};

/// A skeleton with the bones `names`, all at the origin.
fn skeleton(names: &[&str]) -> Skeleton {
    Skeleton {
        bones: names
            .iter()
            .map(|name| {
                Bone::builder()
                    .name((*name).to_owned())
                    .pivot(Vec3::ZERO)
                    .rotation(Vec3::ZERO)
                    .build()
            })
            .collect(),
    }
}

/// Everything parsing produced besides the set.
struct Parsed {
    set: AnimationSet,
    layout: VariableLayout,
    bad: Vec<BadExpression>,
}

/// Parses `animations` (the JSON object under `"animations"`) for bones `body` and `arm`.
fn parse(animations: &str, merge_multiline: bool) -> Parsed {
    let json =
        format!(r#"{{"format_version":"1.8.0","animations":{animations}}}"#);
    let mut layout = VariableLayout::default();
    let mut unknown = BTreeSet::new();
    let mut bad = Vec::new();
    let set = AnimationSet::parse(
        json.as_bytes(),
        &skeleton(&["body", "arm"]),
        &mut CompileCtx::builder()
            .layout(&mut layout)
            .unknown(&mut unknown)
            .bad(&mut bad)
            .merge_multiline(merge_multiline)
            .file("test.animation.json")
            .build(),
    )
    .expect("parses");
    Parsed { set, layout, bad }
}

/// The animation `name` of `parsed`.
fn animation<'a>(parsed: &'a Parsed, name: &str) -> &'a Animation {
    parsed.set.get(name).expect("animation exists")
}

/// Samples `channel` at `t` with a default environment over `layout`.
fn sample(channel: &Channel, layout: &VariableLayout, t: f32) -> Vec3 {
    let mut vars = Variables::new(layout);
    let state = EntityState::default();
    let mut rng = fastrand::Rng::with_seed(3);
    let mut env = Env::builder()
        .vars(&mut vars)
        .state(&state)
        .main(MainState::Idle)
        .anim_time(t)
        .rng(&mut rng)
        .legacy_division(true)
        .build();
    channel.sample(t, &mut env)
}

/// The rotation channel of the first track.
fn rotation(animation: &Animation) -> &Channel {
    animation
        .tracks
        .first()
        .and_then(|track| track.rotation.as_ref())
        .expect("rotation channel")
}

/// Asserts two vectors are within 1e-4.
fn close(actual: Vec3, expected: Vec3) {
    assert!(actual.abs_diff_eq(expected, 1e-4), "{actual} != {expected}");
}

/// The segment before a keyframe ends on its `pre`; the one after starts from its `post`.
#[test]
fn pre_and_post_differ_across_a_keyframe() {
    let parsed = parse(
        r#"{"a":{"bones":{"body":{"rotation":{
            "0.0":[0,0,0],"1.0":{"pre":[10,0,0],"post":[20,0,0]},"2.0":[20,0,0]}}}}}"#,
        false,
    );
    let channel = rotation(animation(&parsed, "a"));
    // Rotations come out in YSM's frame: radians with X negated. Just before the key the
    // segment ends on its `pre`; on the key itself YSM already holds its `post`.
    close(
        sample(channel, &parsed.layout, 0.9999),
        Vec3::new(-10f32.to_radians(), 0., 0.),
    );
    close(
        sample(channel, &parsed.layout, 1.0),
        Vec3::new(-20f32.to_radians(), 0., 0.),
    );
    close(
        sample(channel, &parsed.layout, 1.5),
        Vec3::new(-20f32.to_radians(), 0., 0.),
    );
    close(
        sample(channel, &parsed.layout, 0.5),
        Vec3::new(-5f32.to_radians(), 0., 0.),
    );
}

/// Catmull–Rom segments use the neighbouring keys as control points.
#[test]
fn catmullrom_matches_the_reference_value() {
    let key =
        |v: f32| format!(r#"{{"post":[{v},0,0],"lerp_mode":"catmullrom"}}"#);
    let parsed = parse(
        &format!(
            r#"{{"a":{{"bones":{{"body":{{"rotation":{{"0":{},"1":{},"2":{},"3":{}}}}}}}}}}}"#,
            key(0.),
            key(10.),
            key(30.),
            key(30.)
        ),
        false,
    );
    let (p0, p1, p2, p3, t) = (0f32, 10f32, 30f32, 30f32, 0.5f32);
    let reference = 0.5
        * (2. * p1
            + (-p0 + p2) * t
            + (2. * p0 - 5. * p1 + 4. * p2 - p3) * t * t
            + (-p0 + 3. * p1 - 3. * p2 + p3) * t * t * t);
    close(
        sample(rotation(animation(&parsed, "a")), &parsed.layout, 1.5),
        Vec3::new(-reference.to_radians(), 0., 0.),
    );
}

/// `step` and other modes interpolate linearly, as YSM does.
#[test]
fn step_is_linear() {
    let parsed = parse(
        r#"{"a":{"bones":{"body":{"position":{
            "0":{"post":[0,0,0],"lerp_mode":"step"},"1":[0,16,0]}}}}}"#,
        false,
    );
    let channel = animation(&parsed, "a")
        .tracks
        .first()
        .and_then(|track| track.position.as_ref())
        .expect("position");
    // Pixels become blocks.
    close(sample(channel, &parsed.layout, 0.5), Vec3::new(0., 0.5, 0.));
}

/// Looping wraps, holding and playing once stop at the end.
#[test]
fn loop_modes_past_the_end() {
    let parsed = parse(
        r#"{"l":{"loop":true,"animation_length":1,"bones":{}},
            "h":{"loop":"hold_on_last_frame","animation_length":1,"bones":{}},
            "o":{"animation_length":1,"bones":{}}}"#,
        false,
    );
    let (l, h, o) = (
        animation(&parsed, "l"),
        animation(&parsed, "h"),
        animation(&parsed, "o"),
    );
    assert_eq!(
        (l.mode, h.mode, o.mode),
        (LoopMode::Loop, LoopMode::Hold, LoopMode::Once)
    );
    let local = |a: &Animation| a.mode.local_time(a.length, 1.25);
    assert!((local(l) - 0.25).abs() < 1e-6);
    assert!((local(h) - 1.0).abs() < 1e-6);
    assert!((local(o) - 1.0).abs() < 1e-6);
    let finished = |a: &Animation| a.mode.finished(a.length, 1.25);
    assert!(finished(o) && !finished(h) && !finished(l));
}

/// Without `animation_length`, an animation lasts until its last bone key.
#[test]
fn length_is_the_last_bone_key_when_absent() {
    let parsed = parse(
        r#"{"a":{"bones":{"body":{"rotation":{"0.5":[1,0,0],"2.0":[2,0,0]}}},
                 "timeline":{"3.0":"v.x = 1;"}},
            "b":{"bones":{"body":{"rotation":[1,0,0]}}}}"#,
        false,
    );
    assert!((animation(&parsed, "a").length - 2.0).abs() < 1e-6);
    assert_eq!(animation(&parsed, "b").length, f32::INFINITY);
}

/// A bare value is one key at time 0 for every axis.
#[test]
fn single_value_channels_are_constant() {
    let parsed = parse(
        r#"{"a":{"bones":{"body":{"rotation":[5,0,0],"scale":2}}}}"#,
        false,
    );
    let track = animation(&parsed, "a").tracks.first().expect("track");
    for t in [0., 3.] {
        close(
            sample(
                track.rotation.as_ref().expect("rotation"),
                &parsed.layout,
                t,
            ),
            Vec3::new(-5f32.to_radians(), 0., 0.),
        );
        close(
            sample(track.scale.as_ref().expect("scale"), &parsed.layout, t),
            Vec3::splat(2.),
        );
    }
}

/// An expression that does not compile reads 0 and is reported with its place.
#[test]
fn bad_expressions_degrade_to_zero() {
    let parsed = parse(
        r#"{"wave":{"bones":{"arm":{"rotation":["1 +", "10", 0]}}}}"#,
        false,
    );
    close(
        sample(rotation(animation(&parsed, "wave")), &parsed.layout, 0.),
        Vec3::new(0., -10f32.to_radians(), 0.),
    );
    let [bad] = parsed.bad.as_slice() else {
        panic!("one bad expression: {:?}", parsed.bad);
    };
    assert!(bad.location.contains("wave") && bad.location.contains("arm"));
}

/// Bones the model does not have are skipped.
#[test]
fn unknown_bones_are_skipped() {
    let parsed = parse(
        r#"{"a":{"bones":{"tail":{"rotation":[1,0,0]},"arm":{"rotation":[2,0,0]}}}}"#,
        false,
    );
    let tracks = &animation(&parsed, "a").tracks;
    assert_eq!(tracks.len(), 1);
    assert_eq!(tracks.first().map(|t| t.bone), Some(1));
}

/// With `merge_multiline_expr`, a timeline key's lines run as one program.
#[test]
fn timeline_lines_merge() {
    let parsed = parse(
        r#"{"a":{"timeline":{"0.0":["v.a = 1;","v.b = v.a + 1;"]}}}"#,
        true,
    );
    let animation = animation(&parsed, "a");
    let [(time, program)] = animation.timeline.as_slice() else {
        panic!("one program");
    };
    assert_eq!(*time, 0.);
    let mut layout = parsed.layout.clone();
    let mut vars = Variables::new(&layout);
    let state = EntityState::default();
    let mut rng = fastrand::Rng::with_seed(3);
    let mut env = Env::builder()
        .vars(&mut vars)
        .state(&state)
        .main(MainState::Idle)
        .anim_time(0.)
        .rng(&mut rng)
        .legacy_division(true)
        .build();
    program.eval(&mut env);
    let read = voxel_ysm::molang::Program::compile(
        "v.b",
        &mut layout,
        &mut BTreeSet::new(),
    )
    .expect("compiles");
    assert_eq!(read.eval(&mut env), 2.);
}

/// Mixed field shapes retain their positions, sorted times and valid neighbouring tracks.
#[test]
fn typed_channels_keep_timed_keys_and_tolerate_malformed_siblings() {
    let parsed = parse(
        r#"{
        "bad":[1,2],
        "walk":{"loop":"true","animation_length":{},"bones":{
            "body":{"scale":{"pre":99,"custom":{"nested":[{}]},
                             "1":{"pre":null,"vector":[2],"post":[3,false,5,88]},
                             "0":[1,2]}},
            "arm":{"rotation":null,"position":{"vector":[16]}}
        }},
        "run":{"loop":"loop","bones":false}
    }"#,
        false,
    );
    assert_eq!(animation(&parsed, "bad").tracks.len(), 0);
    let walk = animation(&parsed, "walk");
    assert_eq!(walk.mode, LoopMode::Loop);
    assert_eq!(animation(&parsed, "run").mode, LoopMode::Loop);
    let mut tracks = walk.tracks.iter();
    let body = tracks.next().expect("body");
    let scale = body.scale.as_ref().expect("scale channel");
    assert_eq!(scale.keys.len(), 2);
    close(sample(scale, &parsed.layout, 0.), Vec3::new(1., 2., 0.));
    close(sample(scale, &parsed.layout, 0.5), Vec3::new(0.5, 1., 0.));
    close(sample(scale, &parsed.layout, 1.), Vec3::new(3., 0., 5.));
    let arm = tracks.next().expect("arm");
    close(
        sample(arm.rotation.as_ref().expect("null key"), &parsed.layout, 0.),
        Vec3::ZERO,
    );
    close(
        sample(
            arm.position.as_ref().expect("single vector"),
            &parsed.layout,
            0.,
        ),
        Vec3::new(-1., 1., 1.),
    );
    assert!(arm.scale.is_none());
}

/// Repeated known fields and timestamp keys take the last value without dropping neighbouring clips.
#[test]
fn repeated_members_keep_the_last_authored_value() {
    let parsed = parse(
        r#"{
        "other":{},
        "repeat":{"loop":false,"loop":true,"bones":{"body":{
            "scale":false,"scale":{"0":[9],"0":{"post":[2],"post":[3]}}
        }}}
    }"#,
        false,
    );
    let clip = animation(&parsed, "repeat");
    assert_eq!(clip.mode, LoopMode::Loop);
    let scale = clip
        .tracks
        .first()
        .and_then(|track| track.scale.as_ref())
        .expect("scale channel");
    assert_eq!(scale.keys.len(), 1);
    close(sample(scale, &parsed.layout, 0.), Vec3::splat(3.));
    assert!(parsed.set.contains("other"));
}

/// Structural errors at the file boundary remain distinguishable from invalid JSON syntax.
#[test]
fn animations_object_is_required_but_malformed_entries_are_local() {
    use voxel_ysm::animation::AnimationError;
    let bones = skeleton(&[]);
    let mut layout = VariableLayout::default();
    let mut unknown = BTreeSet::new();
    let mut bad = Vec::new();
    let mut ctx = CompileCtx::builder()
        .layout(&mut layout)
        .unknown(&mut unknown)
        .bad(&mut bad)
        .merge_multiline(false)
        .file("fixture")
        .build();
    for file in ["null", "[]", "{}", r#"{"animations":[]}"#] {
        assert!(matches!(
            AnimationSet::parse(file.as_bytes(), &bones, &mut ctx),
            Err(AnimationError::NoAnimations)
        ));
    }
    assert!(matches!(
        AnimationSet::parse(br#"{"animations":{}} trailing"#, &bones, &mut ctx),
        Err(AnimationError::Json(_))
    ));
}

/// Invalid time keys cannot change a clip's length or schedule work on its timeline.
#[test]
fn nonfinite_times_are_ignored_independently() {
    let parsed = parse(
        r#"{"a":{
        "bones":{"body":{"scale":{"0":[1],"NaN":[9],"1":[2],"-inf":[8],"1e99":[7]}}},
        "timeline":{"NaN":"1 +","inf":"1 +","-inf":"1 +","0.5":"v.ok = 1;"},
        "sound_effects":{"0.25":{"effect":"valid"},"-1":{"effect":"negative"},"NaN":{"effect":"invalid"}}
    }}"#,
        false,
    );
    let clip = animation(&parsed, "a");
    assert_eq!(clip.length, 1.);
    let channel = clip
        .tracks
        .first()
        .and_then(|bone| bone.scale.as_ref())
        .expect("scale");
    assert_eq!(
        channel.keys.iter().map(|k| k.time).collect::<Vec<_>>(),
        [0., 1.]
    );
    assert_eq!(
        clip.timeline
            .iter()
            .map(|(time, _)| *time)
            .collect::<Vec<_>>(),
        [0.25, 0.5]
    );
    assert!(parsed.bad.is_empty());
}

/// Externally tagged objects are not part of Bedrock's boolean/string mode syntax.
#[test]
fn mode_fields_only_accept_their_authored_scalar_shapes() {
    let parsed = parse(
        r#"{
       "object":{"loop":{"loop":null},"bones":{"body":{"scale":{"lerp_mode":{"catmullrom":null},"vector":[1]}}}},
       "escaped":{"loop":"hold_on_last_\u0066rame","bones":{"body":{"scale":{"lerp_mode":"catmull\u0072om","vector":[1]}}}},
       "number":{"loop":0,"bones":{"body":{"scale":{"lerp_mode":0,"vector":[1]}}}}
    }"#,
        false,
    );
    for (name, mode, catmull) in [
        ("object", LoopMode::Once, false),
        ("escaped", LoopMode::Hold, true),
        ("number", LoopMode::Once, false),
    ] {
        let clip = animation(&parsed, name);
        assert_eq!(clip.mode, mode);
        let key = clip
            .tracks
            .first()
            .and_then(|bone| bone.scale.as_ref())
            .and_then(|channel| channel.keys.first())
            .expect("key");
        assert_eq!(key.catmull, catmull);
    }
}

/// A shared authored side compiles once; two explicit sides keep independent programs.
#[test]
fn detailed_keyframes_share_only_the_fallback_expression() {
    use std::sync::Arc;
    use voxel_ysm::animation::Scalar;

    for (fields, shared, failures) in [
        (r#""vector":["v.a","1 +",0]"#, true, 1),
        (r#""pre":["v.a","1 +",0]"#, true, 1),
        (r#""post":["v.a","1 +",0]"#, true, 1),
        (r#""pre":"v.a","post":"v.b","vector":"1 +""#, false, 0),
        (r#""pre":"v.a","vector":"v.b""#, false, 0),
        (r#""post":"v.b","vector":"v.a""#, false, 0),
    ] {
        let source = format!(
            r#"{{"a":{{"bones":{{"body":{{"scale":{{{fields}}}}}}}}}}}"#
        );
        let parsed = parse(&source, false);
        let key = animation(&parsed, "a")
            .tracks
            .first()
            .and_then(|track| track.scale.as_ref())
            .and_then(|channel| channel.keys.first())
            .expect("key");
        let (Some(Scalar::Expr(before)), Some(Scalar::Expr(after))) =
            (key.pre.first(), key.post.first())
        else {
            panic!("expected Molang axes")
        };
        assert_eq!(Arc::ptr_eq(before, after), shared, "{fields}");
        assert_eq!(parsed.bad.len(), failures, "{fields}");
    }
}
