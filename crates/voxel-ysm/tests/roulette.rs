//! The animation roulette and its config forms, as `ysm.json`'s properties describe them.

use std::collections::HashMap;

use voxel_ysm::pack::{Diagnostics, Manifest, Pack};
use voxel_ysm::roulette::{FormKind, Slot};

/// A one-bone pack whose properties hold `properties` (JSON object members, without braces).
fn pack(properties: &str) -> (Pack, Diagnostics) {
    pack_with_files(properties, HashMap::new())
}

/// Builds the wheel with model-relative assets, including optional language files.
fn pack_with_files(
    properties: &str,
    mut files: HashMap<String, Vec<u8>>,
) -> (Pack, Diagnostics) {
    let manifest = format!(
        r#"{{"spec":2,"properties":{{"origin_ver":"2.6.5"{properties}}},
        "files":{{"player":{{"model":{{"main":"main.json"}},"texture":["skin.png"]}}}}}}"#
    );
    let geometry = br#"{"format_version":"1.12.0","minecraft:geometry":[{
        "description":{"texture_width":64,"texture_height":64},
        "bones":[{"name":"Head","pivot":[0,24,0]}]}]}"#;
    files.insert("main.json".into(), geometry.to_vec());
    Pack::build(
        Manifest::parse(manifest.as_bytes()).expect("manifest"),
        &files,
        None,
    )
    .expect("builds")
}

/// An animation slot.
fn animation(name: &str, label: &str) -> Slot {
    Slot::Animation {
        name: name.to_owned(),
        label: label.to_owned(),
    }
}

/// Keys and values decide each slot's kind; unnamed slots are left out and order is kept.
#[test]
fn slots_follow_the_key_and_value_rules() {
    let (pack, diagnostics) = pack(
        r##","extra_animation":{"extra0":"挥手","extra1":"#btn","#cat":"分类",
            "#return":"返回","extra2":""},
        "extra_animation_classify":[{"id":"cat","extra_animation":{}}],
        "extra_animation_buttons":[{"id":"btn","name":"设置","config_forms":[]}]"##,
    );
    assert_eq!(
        pack.roulette.root,
        [
            animation("extra0", "挥手"),
            Slot::Button {
                id: "btn".to_owned()
            },
            Slot::Wheel {
                id: "cat".to_owned(),
                label: "分类".to_owned()
            },
            Slot::Return,
        ]
    );
    assert_eq!(
        pack.roulette
            .label(None, 0)
            .unwrap()
            .text(Default::default()),
        "挥手"
    );
    assert!(
        diagnostics.roulette.is_empty(),
        "{:?}",
        diagnostics.roulette
    );
}

/// Sub-wheels and buttons are found by their ids.
#[test]
fn sub_wheels_and_buttons_are_found() {
    let (pack, _) = pack(
        r##","extra_animation":{"#cat":"分类","extra1":"#btn"},
        "extra_animation_classify":[{"id":"cat","extra_animation":{"extra3":"a"}}],
        "extra_animation_buttons":[{"id":"btn","name":"设置","config_forms":[]}]"##,
    );
    assert_eq!(pack.roulette.wheels["cat"], [animation("extra3", "a")]);
    assert_eq!(pack.roulette.buttons["btn"].name, "设置");
}

/// Ranges, checkboxes and radios all parse; variable names are lowercased.
#[test]
fn forms_parse_all_three_kinds() {
    let (pack, diagnostics) = pack(
        r##","extra_animation":{"extra1":"#btn"},
        "extra_animation_buttons":[{"id":"btn","name":"设置","config_forms":[
            {"type":"range","title":"大小","description":"d","value":"v.Size",
             "step":0.1,"min":0.2,"max":5},
            {"type":"checkbox","title":"猫耳","description":"","value":"v.neko"},
            {"type":"radio","title":"选","description":"","value":"v.type",
             "labels":{"A":"v.type=0;","B":"v.type=1;"}}]}]"##,
    );
    assert_eq!(diagnostics.summary(), None);
    let forms = &pack.roulette.buttons["btn"].forms;
    let FormKind::Range { step, min, max } = &forms[0].kind else {
        unreachable!("a range: {forms:?}");
    };
    let (title, description) = (&forms[0].title, &forms[0].description);
    assert_eq!((title.as_str(), description.as_str()), ("大小", "d"));
    assert_eq!(forms[0].var, "v.size");
    assert!((step - 0.1).abs() < 1e-6 && (min - 0.2).abs() < 1e-6);
    assert!((max - 5.).abs() < 1e-6);
    assert!(matches!(forms[1].kind, FormKind::Checkbox));
    assert_eq!(forms[1].var, "v.neko");
    let FormKind::Radio { options, .. } = &forms[2].kind else {
        unreachable!("a radio: {forms:?}");
    };
    assert_eq!(forms[2].var, "v.type");
    let labels: Vec<_> =
        options.iter().map(|(label, _)| label.as_str()).collect();
    assert_eq!(labels, ["A", "B"]);
}

/// Slots naming no wheel or button, and forms not naming a variable, are left out and
/// reported.
#[test]
fn missing_ids_and_bad_vars_are_reported() {
    let (pack, diagnostics) = pack(
        r##","extra_animation":{"#nope":"x","extra1":"#none","extra2":"#btn"},
        "extra_animation_buttons":[{"id":"btn","name":"b","config_forms":[
            {"type":"checkbox","title":"t","description":"","value":"1+2"}]}]"##,
    );
    assert_eq!(
        pack.roulette.root,
        [Slot::Button {
            id: "btn".to_owned()
        }]
    );
    assert!(pack.roulette.buttons["btn"].forms.is_empty());
    let report = diagnostics.roulette.join("\n");
    for needle in ["nope", "none", "1+2"] {
        assert!(report.contains(needle), "{report}");
    }
    let summary = diagnostics.summary().expect("reported");
    assert!(summary.contains("nope"), "{summary}");
}

/// A pack without these fields has an empty roulette.
#[test]
fn no_roulette_is_empty() {
    let (pack, diagnostics) = pack("");
    assert!(pack.roulette.root.is_empty());
    assert!(pack.roulette.wheels.is_empty());
    assert!(pack.roulette.buttons.is_empty());
    assert_eq!(diagnostics.summary(), None);
}

/// An option whose statement does not compile keeps its place, so later options keep the
/// index the radio's variable is compared with; it is reported.
#[test]
fn broken_options_keep_their_place() {
    let (pack, diagnostics) = pack(
        r##","extra_animation":{"extra1":"#btn"},
        "extra_animation_buttons":[{"id":"btn","name":"b","config_forms":[
            {"type":"radio","title":"t","description":"","value":"v.type",
             "labels":{"A":"v.type=0;","B":"((","C":"v.type=2;"}}]}]"##,
    );
    let FormKind::Radio { options, .. } =
        &pack.roulette.buttons["btn"].forms[0].kind
    else {
        unreachable!("a radio");
    };
    let labels: Vec<_> =
        options.iter().map(|(label, _)| label.as_str()).collect();
    assert_eq!(labels, ["A", "B", "C"]);
    assert!(diagnostics.roulette.join("\n").contains('B'));
}

/// A form names every variable it may change: its own and those its options assign.
#[test]
fn forms_name_the_variables_they_write() {
    let (pack, _) = pack(
        r##","extra_animation":{"extra1":"#btn"},
        "extra_animation_buttons":[{"id":"btn","name":"b","config_forms":[
            {"type":"radio","title":"t","description":"","value":"v.type",
             "labels":{"A":"v.type=0;","B":"v.type=1; v.Hat = v.type * 2;"}},
            {"type":"checkbox","title":"c","description":"","value":"v.neko"}]}]"##,
    );
    let forms = &pack.roulette.buttons["btn"].forms;
    let mut radio: Vec<&str> = forms[0].writes().collect();
    radio.sort_unstable();
    assert_eq!(radio, ["v.hat", "v.type"]);
    assert_eq!(forms[1].writes().collect::<Vec<_>>(), ["v.neko"]);
}

/// A slot added through the public model API uses its own text even without parser metadata.
#[test]
fn manually_built_slots_keep_their_labels_and_targets() {
    use voxel_ysm::pack::ModelText;
    use voxel_ysm::roulette::{ConfigButton, Roulette};

    let mut roulette = Roulette {
        root: vec![animation("wave", "Wave")],
        ..Roulette::default()
    };
    roulette.buttons.insert(
        "cfg".into(),
        ConfigButton {
            name: "Settings".into(),
            forms: Vec::new(),
        },
    );
    roulette
        .root
        .extend([Slot::Button { id: "cfg".into() }, Slot::Return]);
    roulette.root.swap(0, 1);
    for (slot, expected) in
        roulette.root.iter().zip(["Settings", "Wave", "Back"])
    {
        assert_eq!(
            roulette.slot_text(None, slot, ModelText::default(), "Back"),
            expected
        );
    }
    assert_eq!(
        roulette.label(None, 0).unwrap().text(ModelText::default()),
        "Settings"
    );
    assert_eq!(roulette.root[0].button_id(), Some("cfg"));
    roulette.buttons.get_mut("cfg").unwrap().name = "Changed".into();
    roulette.root.insert(0, animation("late", "Added later"));
    assert_eq!(
        roulette.label(None, 0).unwrap().text(ModelText::default()),
        "Added later"
    );
    assert_eq!(
        roulette.label(None, 1).unwrap().text(ModelText::default()),
        "Changed"
    );
}

/// Aliases retain distinct keys for one target after reordering and inside a nested wheel.
#[test]
fn aliases_follow_their_slots_after_reordering() {
    let (mut pack, _) = pack_with_files(
        r##","extra_animation":{"a":"#cfg","b":"#cfg","#cat":"Menu"},
        "extra_animation_classify":[{"id":"cat","extra_animation":{"a":"#cfg","b":"#cfg","#return":"Up"}}],
        "extra_animation_buttons":[{"id":"cfg","name":"Settings"}]"##,
        HashMap::from([("lang/en_us.json".into(), br#"{
          "properties.extra_animation.a":"First","properties.extra_animation.b":"Second",
          "properties.extra_animation_classify.cat.extra_animation.a":"Nested first"
        }"#.to_vec())])
    );
    pack.roulette.root.reverse();
    pack.roulette.wheels.get_mut("cat").unwrap().reverse();
    let language = pack.languages.select("en_us");
    for (wheel, slots, expected) in [
        (None, &pack.roulette.root, ["Menu", "Second", "First"]),
        (
            Some("cat"),
            &pack.roulette.wheels["cat"],
            ["Up", "Second", "Nested first"],
        ),
    ] {
        for (index, (slot, text)) in slots.iter().zip(expected).enumerate() {
            assert_eq!(
                pack.roulette.slot_text(wheel, slot, language, "Back"),
                text
            );
            assert_eq!(
                pack.roulette.label(wheel, index).unwrap().text(language),
                text
            );
        }
        assert_eq!(slots[1].button_id(), Some("cfg"));
        assert_eq!(slots[2].button_id(), Some("cfg"));
    }
}
