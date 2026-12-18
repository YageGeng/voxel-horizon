//! Check the shipped geology art independently of the texture generator.
#![cfg(feature = "client")]

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use bevy::asset::RenderAssetUsages;
use bevy::image::{CompressedImageFormats, Image, ImageSampler, ImageType};
use bevy::math::Vec3;
use serde::Deserialize;
use serde_json::{Value, json};
use voxel_block::ModelFile;

/// Count only distinct files actually read under the shipped asset namespace.
struct Art {
    root: PathBuf,
    checked: BTreeSet<String>,
}

impl Art {
    /// Record the relative path so a missing or duplicate binding identifies its file.
    fn read(&mut self, path: String) -> Vec<u8> {
        let bytes = std::fs::read(self.root.join(&path)).expect(&path);
        assert!(self.checked.insert(path.clone()), "duplicate {path}");
        bytes
    }

    /// Parse a JSON asset by its extensionless pack path.
    fn json(&mut self, path: &str) -> Value {
        serde_json::from_slice(&self.read(format!("{path}.json"))).expect(path)
    }

    /// Check opacity before composition, including the UV patch used on ground nuggets.
    fn check_png(&mut self, texture: &str) {
        let image = Image::from_buffer(
            &self.read(format!("textures/{texture}.png")),
            ImageType::Extension("png"),
            CompressedImageFormats::empty(),
            true,
            ImageSampler::nearest(),
            RenderAssetUsages::MAIN_WORLD,
        )
        .expect(texture);
        assert_eq!((image.width(), image.height()), (32, 32), "{texture}");
        let bytes = image.data.expect("decoded RGBA pixels");
        let (pixels, rest) = bytes.as_chunks::<4>();
        assert!(rest.is_empty() && pixels.len() == 32 * 32, "{texture}");
        if texture.starts_with("block/") {
            assert!(pixels.iter().all(|p| p[3] == 255), "{texture}");
        } else {
            assert!(pixels.iter().any(|p| p[3] == 0), "{texture}");
            assert!(pixels.iter().any(|p| p[3] != 0), "{texture}");
        }
        if texture.ends_with("_nugget") {
            // Every texel sampled by the model must survive the cutout test.
            for row in pixels.as_chunks::<32>().0.iter().skip(12).take(8) {
                assert!(
                    row.iter().skip(12).take(8).all(|p| p[3] == 255),
                    "{texture}"
                );
            }
        }
    }

    /// Validate inherited geometry and the texture variables that select this material.
    fn check_model(&mut self, path: &str, parent: &str, textures: Value) {
        let model = self.json(&format!("models/{path}"));
        assert_eq!(
            model.get("parent"),
            Some(&json!(format!("horizon:{parent}"))),
            "{path}"
        );
        assert!(model.get("elements").is_none(), "{path}");
        let slots = model.get("textures").expect(path);
        for (key, value) in
            textures.as_object().expect("expected texture variables")
        {
            assert_eq!(slots.get(key), Some(value), "{path} {key}");
        }
    }

    /// Check every legal composite and ensure other rocks expose no backing asset.
    fn check_ore(
        &mut self,
        mineral: &str,
        allowed: &[String],
        rocks: &[String],
    ) {
        self.check_png(&format!("ore_overlay/{mineral}"));
        let name = format!("ore_{mineral}");
        let state = self.json(&format!("blockstates/{name}"));
        let variants = state
            .get("variants")
            .and_then(Value::as_object)
            .expect(&name);
        assert_eq!(variants.len(), allowed.len(), "{name}");
        if mineral == "malachite" {
            assert_eq!(
                state
                    .pointer("/variants/host=marble/model")
                    .and_then(Value::as_str),
                Some("horizon:block/ore_malachite_marble")
            );
        }
        for rock in rocks {
            let path = format!("block/{name}_{rock}");
            // A flattened texture would shadow the composite or waste a second layer.
            assert!(
                !self.root.join(format!("textures/{path}.png")).exists(),
                "{path}"
            );
            if !allowed.contains(rock) {
                for dir in ["models", "textures"] {
                    assert!(
                        !self.root.join(format!("{dir}/{path}.json")).exists(),
                        "{path}"
                    );
                }
                continue;
            }
            let model = format!("horizon:{path}");
            assert_eq!(
                variants.get(&format!("host={rock}")),
                Some(&json!({"model": model})),
                "{name} in {rock}"
            );
            self.check_model(&path, "block/cube_all", json!({"all": model}));
            assert_eq!(
                self.json(&format!("textures/{path}")),
                json!({"layers": [
                    {"texture": format!("horizon:block/{rock}_raw")},
                    {"texture": format!("horizon:ore_overlay/{mineral}")}
                ]}),
                "{path}"
            );
        }
    }

    /// Ground finds occupy small, disjoint boxes with their bottom face on the soil.
    fn check_template(&mut self, name: &str, nugget: bool) {
        let model: ModelFile =
            serde_json::from_value(self.json(&format!("models/block/{name}")))
                .expect(name);
        let elements = model.elements.expect("template boxes");
        let (count, height) = if nugget { (2..=3, 3.) } else { (1..=1, 2.) };
        assert!(count.contains(&elements.len()), "{name}");
        for (i, element) in elements.iter().enumerate() {
            // Element rotations would give picking a larger footprint than the visible faces.
            assert!(element.rotation.is_none(), "{name} element {i}");
            let min = Vec3::from(element.from);
            let max = Vec3::from(element.to);
            assert!(
                min.cmplt(max).all() && min.y.abs() < f32::EPSILON,
                "{name}"
            );
            assert!(min.cmpge(Vec3::new(3., 0., 3.)).all(), "{name}");
            assert!(max.cmple(Vec3::new(13., height, 13.)).all(), "{name}");
            for other in elements.iter().take(i) {
                assert!(
                    max.cmplt(other.from.into()).any()
                        || min.cmpgt(other.to.into()).any(),
                    "{name} elements touch"
                );
            }
            assert_eq!(element.faces.len(), 6, "{name}");
            for face in element.faces.values() {
                assert_eq!(face.texture, "#sample", "{name}");
                if nugget {
                    // Model UVs span 16 units, half the source PNG's pixel dimensions.
                    let uv = face.uv.expect("explicit nugget sampling region");
                    assert!(
                        uv.iter().all(|v| (6.0..=10.0).contains(v)),
                        "{uv:?}"
                    );
                }
            }
        }
    }
}

/// Walk the independent manifest and verify every model, variant, texture and icon.
#[test]
fn geology_art_contract() {
    #[derive(Deserialize)]
    struct Manifest {
        rocks: Vec<String>,
        hosts: BTreeMap<String, Vec<String>>,
        metals: Vec<String>,
    }

    let Manifest {
        rocks,
        hosts,
        metals,
    } = serde_json::from_str(include_str!("fixtures/geology.json")).unwrap();
    assert_eq!((rocks.len(), hosts.len(), metals.len()), (9, 22, 10));
    let mut art = Art {
        root: Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../assets/content/assets/horizon"),
        checked: BTreeSet::new(),
    };
    let mut singles = Vec::new();
    let mut items = Vec::new();
    for rock in &rocks {
        for kind in ["raw", "cobble", "bricks", "gravel"] {
            let name = format!("{rock}_{kind}");
            let path = format!("block/{name}");
            art.check_png(&path);
            art.check_model(
                &path,
                "block/cube_all",
                json!({"all": format!("horizon:{path}")}),
            );
            singles.push(name);
        }
        let name = format!("loose_{rock}");
        let sample = format!("horizon:block/{rock}_raw");
        art.check_model(
            &format!("block/{name}"),
            "block/template_loose_rock",
            json!({"sample": sample, "particle": sample}),
        );
        singles.push(name);
        items.push(format!("{rock}_pebble"));
    }
    art.check_template("template_nugget", true);
    art.check_template("template_loose_rock", false);
    for (mineral, allowed) in &hosts {
        art.check_ore(mineral, allowed, &rocks);
        items.push(format!("raw_{mineral}"));
        let ground = format!("ground_{mineral}_nugget");
        if metals.contains(mineral) {
            let item = format!("{mineral}_nugget");
            let sample = format!("horizon:item/{item}");
            art.check_model(
                &format!("block/{ground}"),
                "block/template_nugget",
                json!({"sample": sample, "particle": sample}),
            );
            singles.push(ground);
            items.push(item);
        } else {
            assert!(
                !art.root
                    .join(format!("models/block/{ground}.json"))
                    .exists()
            );
        }
    }
    for name in singles {
        assert_eq!(
            art.json(&format!("blockstates/{name}")),
            json!({"variants": {"": {"model": format!("horizon:block/{name}")}}}),
            "{name}"
        );
    }
    for item in items {
        let path = format!("item/{item}");
        art.check_png(&path);
        art.check_model(
            &path,
            "item/generated",
            json!({"layer0": format!("horizon:{path}")}),
        );
    }
    let count = |prefix: &str, suffix: &str| {
        art.checked
            .iter()
            .filter(|p| p.starts_with(prefix) && p.ends_with(suffix))
            .count()
    };
    let stones = count("textures/block/", ".png");
    let overlays = count("textures/ore_overlay/", ".png");
    let composites = count("textures/block/", ".json");
    let icons = count("textures/item/", ".png");
    let states_files = count("blockstates/", ".json");
    let block_models = count("models/block/", ".json");
    let item_models = count("models/item/", ".json");
    assert_eq!((stones, overlays, composites, icons), (36, 22, 51, 41));
    assert_eq!((states_files, block_models, item_models), (77, 108, 41));
}
