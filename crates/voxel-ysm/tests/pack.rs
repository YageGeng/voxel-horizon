//! Model packs: the `ysm.json` index, its files and the shipped default model.

use std::collections::HashMap;
use std::path::PathBuf;

use voxel_ysm::animation::{BadExpression, Scalar};
use voxel_ysm::molang::MolangError;
use voxel_ysm::pack::{Diagnostics, Fallback, Manifest, Pack, PackError};
use voxel_ysm::roulette::{ConfigForm, FormKind, Slot};

/// The shipped default model's folder.
fn shipped() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/ysm/default")
}

/// The default model loads with every expression compiled and every name known.
#[test]
fn shipped_default_loads_cleanly() {
    let (pack, diagnostics) = Pack::read_dir(&shipped()).expect("loads");
    assert!(diagnostics.bad.is_empty(), "{:?}", diagnostics.summary());
    assert!(diagnostics.unknown.is_empty(), "{:?}", diagnostics.unknown);
    let main = &pack.main.skeleton;
    for bone in ["Head", "AllHead", "RightHandLocator", "LeftHandLocator"] {
        assert!(main.find(bone).is_some(), "main lacks {bone}");
    }
    let arm = &pack.arm.as_ref().expect("arm model").skeleton;
    for bone in ["RightArm", "LeftArm"] {
        assert!(arm.find(bone).is_some(), "arm lacks {bone}");
    }
    for name in [
        "idle",
        "walk",
        "run",
        "jump",
        "swim",
        "swim_stand",
        "swing_hand",
        "hold_mainhand:pickaxe",
        "swing:knap",
        "hold_mainhand:knap",
        "hold_offhand:knap",
    ] {
        assert!(pack.animations.contains(name), "missing {name}");
    }
    assert!(pack.arm_animations.contains("parallel0"));
    assert!(pack.properties.legacy);
    assert!(pack.properties.merge_multiline);
    assert!((pack.properties.height_scale - 0.7).abs() < 1e-6);
    assert_eq!(pack.texture(), "textures/default.png");
}

/// A minimal manifest naming `main` as the main model.
fn manifest(spec: u32) -> Vec<u8> {
    format!(
        r#"{{"spec":{spec},"metadata":{{"name":"t"}},
            "files":{{"player":{{"model":{{"main":"models/main.json"}},
            "animation":{{"main":"animations/main.animation.json"}},
            "texture":["textures/skin.png"]}}}}}}"#
    )
    .into_bytes()
}

/// A missing file is reported by its path.
#[test]
fn missing_file_names_the_file() {
    let manifest = Manifest::parse(&manifest(2)).expect("parses");
    assert_eq!(
        manifest.files(),
        [
            "models/main.json",
            "animations/main.animation.json",
            "textures/skin.png"
        ]
    );
    let Err(PackError::MissingFile { file }) =
        Pack::build(manifest, &HashMap::new(), None)
    else {
        unreachable!("the main model is missing");
    };
    assert_eq!(file, "models/main.json");
}

/// Only spec 2 is read.
#[test]
fn spec_other_than_two_is_rejected() {
    assert!(matches!(
        Manifest::parse(&manifest(3)),
        Err(PackError::Spec { found: 3 })
    ));
}

/// The warning lists the count and at most five places.
#[test]
fn summary_lists_at_most_five_locations() {
    let diagnostics = Diagnostics {
        bad: (0..7)
            .map(|i| BadExpression {
                location: format!("place{i}"),
                error: MolangError::Lex { at: 0 },
            })
            .collect(),
        unknown: ["q.mystery".to_owned()].into(),
        ..Diagnostics::default()
    };
    let summary = diagnostics.summary().expect("has problems");
    assert!(summary.contains('7'), "{summary}");
    assert_eq!(
        (0..7)
            .filter(|i| summary.contains(&format!("place{i}")))
            .count(),
        5
    );
    assert!(summary.contains("q.mystery"), "{summary}");
    assert_eq!(Diagnostics::default().summary(), None);
}

/// Geometry JSON with bones `names`.
fn geometry(names: &[&str]) -> Vec<u8> {
    let bones: Vec<String> = names
        .iter()
        .map(|name| format!(r#"{{"name":"{name}","pivot":[0,24,0]}}"#))
        .collect();
    format!(
        r#"{{"format_version":"1.12.0","minecraft:geometry":[{{
        "description":{{"texture_width":64,"texture_height":64}},
        "bones":[{}]}}]}}"#,
        bones.join(",")
    )
    .into_bytes()
}

/// An animation file turning bone `bone` by `pitch` degrees in each animation of `names`.
fn turns(bone: &str, names: &[(&str, f32)]) -> Vec<u8> {
    let animations: Vec<String> = names
        .iter()
        .map(|(name, pitch)| {
            format!(
                r#""{name}":{{"loop":true,"bones":{{"{bone}":{{"rotation":[{pitch},0,0]}}}}}}"#
            )
        })
        .collect();
    format!(
        r#"{{"format_version":"1.8.0","animations":{{{}}}}}"#,
        animations.join(",")
    )
    .into_bytes()
}

/// A pack with a `Head` bone whose own animation is `idle`, optionally with arms (a
/// `RightArm` bone), completed from `fallback`.
fn completed(arms: bool, fallback: &Fallback) -> (Pack, Diagnostics) {
    let arm_model = if arms { r#","arm":"arm.json""# } else { "" };
    let manifest = format!(
        r#"{{"spec":2,"files":{{"player":{{"model":{{"main":"main.json"{arm_model}}},
        "animation":{{"main":"main.animation.json"}},"texture":["skin.png"]}}}}}}"#
    );
    let files = HashMap::from([
        ("main.json".to_owned(), geometry(&["Head"])),
        ("arm.json".to_owned(), geometry(&["RightArm"])),
        (
            "main.animation.json".to_owned(),
            turns("Head", &[("idle", 0.)]),
        ),
    ]);
    Pack::build(
        Manifest::parse(manifest.as_bytes()).expect("manifest"),
        &files,
        Some(fallback),
    )
    .expect("builds")
}

/// The size of the authored pitch, in degrees, that `animation` holds `bone` at.
fn pitch(animation: &voxel_ysm::animation::Animation, bone: u16) -> f32 {
    let track = animation
        .tracks
        .iter()
        .find(|track| track.bone == bone)
        .expect("bone animated");
    let channel = track.rotation.as_ref().expect("rotates");
    let Some(Scalar::Const(x)) = channel.keys.first().map(|key| &key.post[0])
    else {
        unreachable!("a constant pitch");
    };
    // Keys hold authored degrees; the sign flips only when sampled into YSM's frame.
    x.abs()
}

/// The default model fills in animations the pack lacks, keeps the pack's own, and drops
/// tracks for bones the pack does not have, without warnings.
#[test]
fn fallback_fills_missing_animations() {
    let fallback = Fallback {
        body: vec![
            (
                "main.animation.json".to_owned(),
                turns("Head", &[("idle", 10.), ("swim", 30.)]),
            ),
            // `Tail` is a bone only the default model has.
            (
                "tail.animation.json".to_owned(),
                turns("Tail", &[("wag", 5.)]),
            ),
        ],
        arm: Vec::new(),
        merge_multiline: true,
    };
    let (pack, diagnostics) = completed(false, &fallback);
    assert_eq!(diagnostics.summary(), None);
    let head = pack.main.skeleton.find("Head").expect("head");
    assert!((pitch(pack.animations.get("idle").unwrap(), head)).abs() < 1e-4);
    assert!(
        (pitch(pack.animations.get("swim").unwrap(), head) - 30.).abs() < 1e-4
    );
    assert!(pack.animations.get("wag").unwrap().tracks.is_empty());
}

/// First-person arm animations are only filled in for packs with an arm model.
#[test]
fn fallback_fills_arms_only_with_an_arm_model() {
    let fallback = Fallback {
        body: Vec::new(),
        arm: vec![(
            "fp.arm.animation.json".to_owned(),
            turns("RightArm", &[("parallel0", 20.)]),
        )],
        merge_multiline: true,
    };
    let (bare, _) = completed(false, &fallback);
    assert!(!bare.arm_animations.contains("parallel0"));
    let (armed, _) = completed(true, &fallback);
    assert!(armed.arm_animations.contains("parallel0"));
}

/// The fallback is the default model's animation files but `extra`, split by role.
#[test]
fn fallback_of_the_shipped_default() {
    let root = shipped();
    let manifest =
        Manifest::parse(&std::fs::read(root.join("ysm.json")).unwrap())
            .unwrap();
    let files = manifest
        .files()
        .into_iter()
        .filter(|file| file.ends_with(".json"))
        .map(|file| {
            let bytes = std::fs::read(root.join(&file)).unwrap();
            (file, bytes)
        })
        .collect();
    let fallback = Fallback::of(&manifest, &files);
    let names = |files: &[(String, Vec<u8>)]| -> Vec<String> {
        files.iter().map(|(name, _)| name.clone()).collect()
    };
    assert_eq!(names(&fallback.arm), ["animations/fp.arm.animation.json"]);
    assert!(
        names(&fallback.body)
            .contains(&"animations/main.animation.json".to_owned())
    );
    assert!(
        !names(&fallback.body)
            .iter()
            .any(|name| name.contains("extra"))
    );
}

/// The default model's roulette: the bow switch, then seven extra animations.
#[test]
fn shipped_default_has_its_roulette() {
    let (pack, diagnostics) = Pack::read_dir(&shipped()).expect("loads");
    assert_eq!(diagnostics.summary(), None);
    let root = &pack.roulette.root;
    assert_eq!(root.len(), 8, "{root:?}");
    assert_eq!(
        root[0],
        Slot::Button {
            id: "extra_config".to_owned()
        }
    );
    let forms = &pack.roulette.buttons["extra_config"].forms;
    assert!(matches!(
        forms.first(),
        Some(ConfigForm { var, kind: FormKind::Checkbox, .. })
            if var == "v.roaming.red_bow_headdress"
    ));
    for n in 0..8 {
        assert!(pack.animations.contains(&format!("extra{n}")), "extra{n}");
    }
    for slot in &root[1..] {
        assert!(
            matches!(slot, Slot::Animation { name, .. } if pack.animations.contains(name))
        );
    }
}

/// A pack with a `Head` bone, animations `idle` and `walking`, controllers `controllers`
/// (the contents of `c.json`, listed in the index) and the function files `functions`
/// (model path, source).
fn with_controllers(
    controllers: &str,
    functions: &[(&str, &str)],
) -> (Pack, Diagnostics) {
    let manifest = r#"{"spec":2,"files":{"player":{"model":{"main":"main.json"},
        "animation":{"main":"main.animation.json"},"texture":["skin.png"],
        "animation_controllers":["c.json"]}}}"#;
    let mut files = HashMap::from([
        ("main.json".to_owned(), geometry(&["Head"])),
        (
            "main.animation.json".to_owned(),
            turns("Head", &[("idle", 10.), ("walking", 30.)]),
        ),
        ("c.json".to_owned(), controllers.as_bytes().to_vec()),
    ]);
    for (path, source) in functions {
        files.insert((*path).to_owned(), source.as_bytes().to_vec());
    }
    let manifest = Manifest::parse(manifest.as_bytes()).expect("manifest");
    assert!(manifest.files().contains(&"c.json".to_owned()));
    Pack::build(manifest, &files, None).expect("builds")
}

/// A chain of `levels` child controllers below `player.main`, each entered from its parent.
fn nested(levels: usize) -> String {
    let entry = r#"{"states":{"default":{"transitions":[{"ysm-entry-a":"1"}]},"ysm-entry-a":{}}}"#;
    let leaf = r#"{"states":{"default":{"animations":["idle"]}}}"#;
    let controllers: Vec<String> = (0..=levels)
        .map(|n| {
            let name = format!("player.main{}", ".a".repeat(n));
            format!(r#""{name}":{}"#, if n < levels { entry } else { leaf })
        })
        .collect();
    format!(
        r#"{{"animation_controllers":{{{}}}}}"#,
        controllers.join(",")
    )
}

/// Five levels of child controllers run; a sixth is reported, as it does not.
#[test]
fn child_controllers_nest_five_deep() {
    let deep = |levels| {
        with_controllers(&nested(levels), &[])
            .1
            .controllers
            .join("\n")
    };
    assert_eq!(deep(5), "");
    assert!(
        deep(6).contains("controller player.main nests"),
        "{}",
        deep(6)
    );
}

/// A model folder listing a controller file it lacks still loads, and names the file.
#[test]
fn missing_controller_file_is_reported_not_fatal() {
    let dir = std::env::temp_dir()
        .join(format!("ysm-pack-{}-missing-ctrl", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp dir");
    let manifest = r#"{"spec":2,"files":{"player":{"model":{"main":"main.json"},
        "animation":{"main":"main.animation.json"},"texture":["skin.png"],
        "animation_controllers":["gone.json"]}}}"#;
    std::fs::write(dir.join("ysm.json"), manifest).expect("manifest");
    std::fs::write(dir.join("main.json"), geometry(&["Head"])).expect("model");
    std::fs::write(
        dir.join("main.animation.json"),
        turns("Head", &[("idle", 10.)]),
    )
    .expect("animation");

    let (_, diagnostics) = Pack::read_dir(&dir).expect("loads");
    assert_eq!(
        diagnostics.controllers,
        ["controller file gone.json is missing"]
    );
}

/// Controllers attach to slots by name; unmatched ones and broken references are reported.
#[test]
fn controllers_attach_to_slots() {
    let controllers = r##"{"format_version":"1.10.0","animation_controllers":{
        "player.post_main":{"states":{
            "default":{"animations":["idle"],"transitions":[{"walking":"q.ground_speed > 1"}]},
            "walking":{"animations":["walking","nope"]},
            "via":{"transitions":[{"ysm-entry-sub":"1"}]},
            "ysm-entry-sub":{}}},
        "player.post_main.sub":{"states":{"default":{"animations":["idle"]}}},
        "#player.post_main2":{"states":{"default":{}}},
        "player.parallel_5":{}}}"##;
    let functions = [(
        "functions/x@player_ctrl_pre_main.molang",
        "return ctrl.state_continue;",
    )];
    let (pack, diagnostics) = with_controllers(controllers, &functions);
    let names: Vec<_> = pack
        .controllers
        .slots
        .iter()
        .map(|s| s.key.name.as_str())
        .collect();
    assert_eq!(names, ["pre_main", "post_main", "parallel_5"]);
    let slot = |n: usize| pack.controllers.slots.get(n).expect("a slot");
    let post = slot(1).bedrock.as_ref().expect("bedrock post_main");
    assert_eq!(post.initial, Some(0));
    assert!(slot(0).coded.is_some());
    assert!(
        slot(2)
            .bedrock
            .as_ref()
            .is_some_and(|c| c.initial.is_none())
    );
    let report = diagnostics.controllers.join("\n");
    assert!(report.contains("#player.post_main2"), "{report}");
    assert!(
        report.contains("nope"),
        "the missing animation is named: {report}"
    );
    assert!(
        !report.contains("player.post_main.sub"),
        "a referenced child is not unmatched: {report}"
    );
}
