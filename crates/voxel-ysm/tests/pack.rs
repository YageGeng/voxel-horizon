//! Model packs: the `ysm.json` index, its files and the shipped default model.

use std::collections::HashMap;
use std::path::PathBuf;

use voxel_ysm::animation::BadExpression;
use voxel_ysm::molang::MolangError;
use voxel_ysm::pack::{Diagnostics, Manifest, Pack, PackError};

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
        Pack::build(manifest, &HashMap::new())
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
