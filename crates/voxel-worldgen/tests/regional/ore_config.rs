//! Ore settings, registry bindings and the remaining cave-floor decoration.
use super::pack;
use glam::IVec3;
use serde_json::{Value, json};
use voxel_block::BlockId;
use voxel_chunk::{Chunk, ChunkPos, LocalPos};
use voxel_worldgen::{
    OreWindow, Rock, ShapeKind, TerrainGenerator, WindowKey, WorldgenConfig,
};

/// The old cave lottery must disappear without changing the open spans or mushroom sites.
#[test]
fn ore_config_retires_clusters() {
    let (rules, mut config) = pack();
    let blocks = &rules.blocks.0;
    // Flat ground at 188 and zero-frequency cave noise give three exact
    // tunnels. This height lifts the two upper tunnels across slice seams.
    config.height_spline = vec![[-1., 60.], [1., 60.]];
    config.continent_frequency = 0.;
    config.mountain_frequency = 0.;
    config.detail_frequency = 0.;
    config.cave_frequency = 0.;
    config.cave_threshold = 1.;
    let g = TerrainGenerator::new(config, blocks).unwrap();
    let mut old_clusters = 0;
    let mut old_rock = 0;
    let mut mushrooms = Vec::new();
    for layer in ChunkPos::MIN_Y..=5 {
        let pos = ChunkPos(IVec3::Y * layer);
        let chunk = g.generate(pos);
        for i in 0..Chunk::VOLUME {
            let local = LocalPos::from_index(i).unwrap();
            let p = pos.origin() + local.as_ivec3();
            let id = chunk.get(local);
            match blocks.block_of(id).name.path() {
                "veloren_coal" | "veloren_iron" => old_clusters += 1,
                "veloren_rock" => old_rock += 1,
                _ => {},
            }
            let mushroom =
                blocks.property(id, "source_sprite") == Some("GlowMushroom");
            if mushroom {
                mushrooms.push(p);
            }
            // Check both solid boundaries and every open cell across the slices at 96 and 128.
            for (floor, roof) in [(40, 60), (81, 97), (122, 132)] {
                if p.y == floor || p.y == roof {
                    assert!(blocks.state(id).solid, "{p}");
                } else if floor < p.y && p.y < roof {
                    assert!(
                        id == BlockId::AIR || (p.y == floor + 1 && mushroom),
                        "{p}"
                    );
                }
            }
        }
    }
    assert_eq!((old_clusters, old_rock), (0, 0));
    // Check independent site % 100 == 3 examples on all three floors.
    assert_eq!(mushrooms.len(), 24);
    for p in [[0, 41, 11], [16, 82, 8], [2, 123, 2]] {
        assert!(mushrooms.contains(&IVec3::from_array(p)), "{p:?}");
    }
}

/// Empty lists still work for single-stone packs, while each retired key gets a path.
#[test]
fn ore_config_legacy_and_minimal_packs() {
    let mut raw: Value =
        serde_json::from_str(include_str!("../fixtures/flat.json")).unwrap();
    let config: WorldgenConfig = serde_json::from_value(raw.clone()).unwrap();
    assert!(config.ores.is_empty() && config.geology.is_none());
    let (rules, _) = pack();
    let g = TerrainGenerator::new(config, &rules.blocks.0).unwrap();
    assert_eq!(
        g.generate(ChunkPos(IVec3::ZERO)).uniform(),
        rules.blocks.0.state_by_name("stone")
    );
    for key in ["min_y", "max_y", "chance"] {
        raw["ores"] = json!([{"block": "coal_ore", (key): 0}]);
        let error = serde_json::from_value::<WorldgenConfig>(raw.clone())
            .unwrap_err()
            .to_string();
        assert!(error.contains("ores[0]") && error.contains(key), "{error}");
    }
}

/// Compare every shipped draw against the design table, independent of the registry order.
#[test]
fn ore_config_defaults() {
    use Rock::*;
    use ShapeKind::*;
    use WindowKey::*;

    const SEDIMENT: &[Rock] = &[Limestone, Shale, Sandstone];
    const METAMORPHIC: &[Rock] = &[Slate, Marble, Gneiss];
    const VOLCANIC: &[Rock] = &[Basalt, Andesite];
    // Key, hosts, inclusive depth, shape, dimensions, density percent, denominator.
    type Window = (
        WindowKey,
        &'static [Rock],
        (i32, i32),
        ShapeKind,
        (i32, i32),
        u8,
        u32,
    );
    type Mineral = (u32, &'static str, u8, &'static [Window]);
    #[rustfmt::skip]
    // Revision 14 defaults: depths halved, cluster and pipe half-heights x0.75,
    // rarities refit so each mineral's yield matches revision 13.
    const CATALOG: &[Mineral] = &[
        (1301, "native_copper", 1, &[
            (Normal, VOLCANIC, (0, 20), Cluster, (14, 8), 25, 24),
            (Mountain, VOLCANIC, (0, 36), Cluster, (14, 8), 25, 15),
        ]),
        (1302, "malachite", 2, &[
            (Normal, &[Limestone, Marble], (0, 40), Cluster, (14, 9), 35, 35),
        ]),
        (1303, "cassiterite", 2, &[
            (Mountain, &[Granite], (0, 88), Cluster, (9, 6), 40, 25),
        ]),
        (1304, "bismuthinite", 2, &[
            (Normal, SEDIMENT, (0, 20), Cluster, (12, 8), 30, 43),
            (Deep, &[Granite], (61, 116), Cluster, (14, 11), 50, 48),
        ]),
        (1305, "sphalerite", 2, &[
            (Normal, VOLCANIC, (0, 20), Cluster, (12, 8), 30, 37),
            (Deep, &[Granite], (61, 116), Cluster, (14, 11), 50, 48),
        ]),
        (1306, "native_gold", 3, &[
            (Normal, &[Granite, Basalt, Andesite], (20, 112), Cluster, (9, 6), 25, 92),
        ]),
        (1307, "native_silver", 3, &[
            (Mountain, &[Granite, Gneiss], (0, 60), Cluster, (8, 5), 20, 94),
            (Deep, &[Granite, Gneiss], (61, 120), Cluster, (9, 7), 36, 105),
        ]),
        (1308, "hematite", 1, &[
            (Normal, VOLCANIC, (0, 36), Cluster, (14, 9), 40, 25),
            (Mountain, VOLCANIC, (0, 48), Cluster, (14, 9), 40, 20),
        ]),
        (1309, "magnetite", 2, &[
            (Normal, SEDIMENT, (0, 36), Cluster, (14, 8), 40, 55),
            (Mountain, SEDIMENT, (0, 44), Cluster, (14, 8), 40, 36),
        ]),
        (1310, "limonite", 2, &[
            (Normal, SEDIMENT, (0, 36), Cluster, (14, 8), 40, 55),
            (Mountain, SEDIMENT, (0, 44), Cluster, (14, 8), 40, 40),
        ]),
        (1311, "lignite", 1, &[
            (Normal, SEDIMENT, (4, 12), Disc, (26, 2), 85, 33),
        ]),
        (1312, "bituminous_coal", 1, &[
            (Normal, SEDIMENT, (20, 25), Disc, (32, 3), 90, 23),
        ]),
        (1313, "graphite", 2, &[
            (Normal, METAMORPHIC, (20, 60), Cluster, (14, 9), 40, 38),
        ]),
        (1314, "sulfur", 2, &[
            // Deep discs almost always miss the upper layer that hosts volcanic sulfur.
            (Normal, VOLCANIC, (10, 30), Disc, (14, 4), 32, 40),
        ]),
        (1315, "cinnabar", 2, &[
            (Mountain, &[Gneiss, Slate], (4, 60), Cluster, (11, 8), 50, 37),
            (Deep, &[Gneiss, Slate], (61, 80), Cluster, (12, 8), 50, 42),
        ]),
        (1316, "saltpeter", 2, &[
            (Normal, SEDIMENT, (3, 18), Disc, (22, 4), 40, 70),
        ]),
        (1317, "sylvite", 2, &[
            (Normal, &[Shale], (4, 18), Disc, (22, 4), 35, 56),
        ]),
        (1318, "borax", 3, &[
            (Normal, &[Limestone, Shale], (3, 18), Disc, (16, 3), 20, 117),
        ]),
        (1319, "halite", 2, &[
            (Normal, SEDIMENT, (20, 30), Disc, (24, 5), 85, 52),
        ]),
        (1320, "lapis_lazuli", 3, &[
            (Normal, &[Limestone, Marble], (3, 48), Cluster, (16, 11), 12, 87),
        ]),
        (1321, "diamond", 4, &[
            (Normal, &[Granite], (32, 124), Pipe, (4, 42), 15, 165),
        ]),
        (1322, "emerald", 4, &[
            (Normal, &[Granite], (32, 124), Pipe, (4, 42), 15, 437),
        ]),
    ];

    let (rules, config) = pack();
    let g = TerrainGenerator::new(config, &rules.blocks.0).unwrap();
    let ores = &g.config().ores;
    let (mut windows, mut combinations, mut nuggets) = (0, 0, 0);
    for &(salt, name, priority, expected) in CATALOG {
        let ore = ores.iter().find(|o| o.salt == salt).expect(name);
        assert_eq!(ore.block.to_string(), format!("horizon:ore_{name}"));
        assert_eq!(ore.priority, priority, "{name}");
        assert_eq!(ore.grade, None, "{name}");
        let nugget =
            (salt <= 1310).then(|| format!("horizon:ground_{name}_nugget"));
        assert_eq!(
            ore.nugget.as_ref().map(ToString::to_string),
            nugget,
            "{name}"
        );
        nuggets += usize::from(ore.nugget.is_some());
        assert_eq!(ore.windows.len(), expected.len(), "{name}");
        windows += ore.windows.len();
        let mut union = std::collections::BTreeSet::new();
        for (
            w,
            &(key, hosts, depths, shape, (size, height), percent, rarity),
        ) in ore.windows.iter().zip(expected)
        {
            assert_eq!((w.key, w.hosts.as_slice()), (key, hosts), "{name}");
            assert_eq!((w.min_depth, w.max_depth), depths, "{name} {key:?}");
            assert_eq!((w.shape, w.size), (shape, size), "{name} {key:?}");
            let dimensions = if shape == Disc {
                (None, Some(height))
            } else {
                (Some(height), None)
            };
            assert_eq!(
                (w.half_height, w.thickness),
                dimensions,
                "{name} {key:?}"
            );
            assert_eq!(
                w.reach(),
                if shape == Pipe { 10 } else { size },
                "{name}"
            );
            assert_eq!(
                w.density.to_bits(),
                (f64::from(percent) / 100.).to_bits(),
                "{name} {key:?}"
            );
            assert_eq!(w.rarity, rarity, "{name} {key:?}");
            union.extend(w.hosts.iter().copied());
        }
        combinations += union.len();
    }
    assert_eq!(
        (ores.len(), windows, combinations, nuggets),
        (22, 30, 51, 10)
    );
}

/// Invalid typed windows must fail before terrain workers can sample or overflow.
#[test]
fn ore_config_rejects_invalid_rules() {
    let (rules, config) = pack();
    type Edit = fn(&mut OreWindow);
    let cases: &[(&str, Edit)] = &[
        ("hosts", |w| w.hosts.clear()),
        ("hosts", |w| w.hosts.push(Rock::Granite)),
        ("hosts", |w| w.hosts = vec![Rock::Basalt]),
        // Reusing a shallow host loses granite from the union without inventing a host.
        ("hosts", |w| w.hosts = vec![Rock::Limestone]),
        ("min_depth", |w| w.min_depth = -1),
        ("min_depth", |w| w.min_depth = 60),
        ("max_depth", |w| w.max_depth = 60),
        ("max_depth", |w| w.max_depth = 1024),
        ("max_depth", |w| w.max_depth = i32::MAX),
        ("size", |w| w.size = 0),
        ("size", |w| w.size = 15),
        ("size", |w| {
            w.shape = ShapeKind::Pipe;
            w.size = 9;
        }),
        ("size", |w| {
            w.shape = ShapeKind::Pipe;
            w.size = i32::MAX;
        }),
        ("half_height", |w| w.half_height = None),
        ("half_height", |w| w.half_height = Some(0)),
        ("half_height", |w| w.half_height = Some(65)),
        ("thickness", |w| w.thickness = Some(1)),
        ("density", |w| w.density = 0.),
        ("density", |w| w.density = 1.01),
        ("density", |w| w.density = f64::NAN),
        ("density", |w| w.density = f64::INFINITY),
        ("density", |w| w.density = f64::NEG_INFINITY),
        ("rarity", |w| w.rarity = 0),
        ("rarity", |w| w.rarity = 1),
    ];
    for &(field, edit) in cases {
        let mut test = config.clone();
        edit(&mut test.ores[3].windows[1]);
        let err = TerrainGenerator::new(test, &rules.blocks.0)
            .err()
            .expect(field)
            .to_string();
        for part in ["ore_bismuthinite", "deep", field] {
            assert!(err.contains(part), "{part}: {err}");
        }
    }
}

/// Malformed JSON must retain the record, window and offending field even for Serde type errors.
#[test]
fn ore_config_reports_json_paths() {
    let (rules, _) = pack();
    let raw: Value = serde_json::from_str(&rules.worldgen.0).unwrap();
    for (field, value) in [
        ("unexpected", json!(true)),
        ("min_depth", json!(2147483648_i64)),
        ("min_depth", json!(120)),
        ("max_depth", json!(false)),
        ("hosts", json!(["granite", "bogus"])),
        ("size", json!("4")),
        ("half_height", Value::Null),
        ("thickness", Value::Null),
        ("density", json!("nan")),
        ("density", json!(0)),
        ("rarity", json!(1)),
        ("rarity", json!(4294967296_u64)),
        ("shape", json!("vein")),
    ] {
        let mut doc = raw.clone();
        doc["ores"][3]["windows"][1][field] = value;
        let err = serde_json::from_value::<WorldgenConfig>(doc)
            .unwrap_err()
            .to_string();
        for part in ["ores[3]", "ore_bismuthinite", "windows[1]", "deep", field]
        {
            assert!(err.contains(part), "{part}: {err}");
        }
    }
    for (field, value) in [
        ("unknown", json!([])),
        ("grade", json!(0)),
        ("grade", json!("poor")),
        ("nugget", json!("bad id")),
        ("salt", json!(-1)),
        ("priority", json!(256)),
        ("windows", json!("invalid")),
    ] {
        let mut doc = raw.clone();
        doc["ores"][3][field] = value;
        let err = serde_json::from_value::<WorldgenConfig>(doc)
            .unwrap_err()
            .to_string();
        for part in ["ores[3]", "ore_bismuthinite", field] {
            assert!(err.contains(part), "{part}: {err}");
        }
    }
    for (field, value) in [("key", json!("Deep")), ("hosts", Value::Null)] {
        let mut doc = raw.clone();
        doc["ores"][3]["windows"][1][field] = value;
        let err = serde_json::from_value::<WorldgenConfig>(doc)
            .unwrap_err()
            .to_string();
        assert!(err.contains("windows[1]") && err.contains(field), "{err}");
    }
    for (index, field) in [(10, "half_height"), (20, "thickness")] {
        let mut doc = raw.clone();
        doc["ores"][index]["windows"][0][field] = Value::Null;
        let err = serde_json::from_value::<WorldgenConfig>(doc)
            .unwrap_err()
            .to_string();
        assert!(err.contains(field) && err.contains("normal"), "{err}");
    }
    // Changing only the shape leaves a forbidden key but omits the new dimension.
    let mut changed = raw;
    changed["ores"][3]["windows"][1]["shape"] = json!("disc");
    let err = serde_json::from_value::<WorldgenConfig>(changed)
        .unwrap_err()
        .to_string();
    assert!(err.contains("half_height") && err.contains("deep"), "{err}");
}

/// Edit the shipped ore as text so duplicate members and oversized numbers reach the decoder.
fn raw_ore_error(original: &str, replacement: &str) -> String {
    let settings = include_str!(
        "../../../../assets/content/data/horizon/worldgen/settings.json"
    );
    let raw = settings.replacen(original, replacement, 1);
    assert!(raw != settings, "missing fixture fragment {original}");
    // Keep failures focused on the offending members instead of dumping the entire pack.
    serde_json::from_str::<WorldgenConfig>(&raw)
        .map(|_| ())
        .expect_err(replacement)
        .to_string()
}

/// A second grade must never hide the first, regardless of value order or JSON escapes.
#[test]
fn ore_config_rejects_duplicate_ore_fields() {
    for grades in [
        r#""grade":"rich","grade":null"#,
        r#""grade":null,"grade":"rich""#,
        r#""grade":null,"gr\u0061de":null"#,
    ] {
        let err = raw_ore_error(
            r#""salt": 1304, "priority": 2, "grade": null"#,
            &format!(r#""salt":1304,"priority":2,{grades}"#),
        );
        for part in ["ores[3].grade", "ore_bismuthinite", "duplicate"] {
            assert!(err.contains(part), "{part}: {err}");
        }
    }
    // A malformed first occurrence must not hide the available mineral name.
    let block = r#""block": "horizon:ore_bismuthinite""#;
    let err = raw_ore_error(block, &format!(r#""block":null,{block}"#));
    for part in ["ores[3].block", "ore_bismuthinite", "duplicate"] {
        assert!(err.contains(part), "{part}: {err}");
    }
}

/// Repeated window fields must fail even when the last value is valid or the key comes later.
#[test]
fn ore_config_rejects_duplicate_window_fields() {
    for (original, replacement, field) in [
        (
            r#""density": 0.50"#,
            r#""density":0,"density":0.5"#,
            "density",
        ),
        (
            r#""density": 0.50"#,
            r#""density":0.5,"density":0"#,
            "density",
        ),
        (
            r#""key": "deep""#,
            r#""size":14,"size":14,"key":"deep""#,
            "size",
        ),
        (r#""key": "deep""#, r#""key":"deep","key":"deep""#, "key"),
        (r#""key": "deep""#, r#""key":null,"key":"deep""#, "key"),
    ] {
        let err = raw_ore_error(original, replacement);
        let path = format!("ores[3].windows[1].{field}");
        for part in [path.as_str(), "ore_bismuthinite", "deep", "duplicate"] {
            assert!(err.contains(part), "{part}: {err}");
        }
    }
}

/// An out-of-range JSON number must retain the same path as other invalid densities.
#[test]
fn ore_config_reports_overflowing_density_path() {
    let err = raw_ore_error(r#""density": 0.50"#, r#""density":1e400"#);
    for part in ["ores[3].windows[1].density", "ore_bismuthinite", "deep"] {
        assert!(err.contains(part), "{part}: {err}");
    }
}

/// Registry diagnostics must refer to the input array before canonical window sorting.
#[test]
fn ore_config_preserves_registry_error_paths() {
    let (rules, mut config) = pack();
    let windows = &mut config.ores[3].windows;
    windows.reverse();
    windows[0].hosts.push(Rock::Basalt);
    let err = TerrainGenerator::new(config, &rules.blocks.0)
        .err()
        .expect("basalt cannot host bismuthinite")
        .to_string();
    for part in [
        "ores[3]",
        "ore_bismuthinite",
        "windows[0]",
        "deep",
        "hosts",
        "basalt",
    ] {
        assert!(err.contains(part), "{part}: {err}");
    }
}

/// Reject conflicting ore identities, misplaced clues, dimension errors and invalid probe bounds.
#[test]
fn ore_config_validates_catalog_and_indicators() {
    let (rules, config) = pack();
    type Edit = fn(&mut WorldgenConfig);
    let cases: &[(&str, Edit)] = &[
        ("geology", |c| c.geology = None),
        ("salt", |c| c.ores[1].salt = c.ores[0].salt),
        ("block", |c| c.ores[1].block = c.ores[0].block.clone()),
        ("priority", |c| c.ores[0].priority = 0),
        ("priority", |c| c.ores[0].priority = 5),
        ("grade", |c| c.ores[0].grade = Some(())),
        ("windows", |c| c.ores[0].windows.clear()),
        ("windows", |c| c.ores[0].windows.extend_from_within(..)),
        ("key", |c| c.ores[0].windows[1].key = WindowKey::Normal),
        ("min_depth", |c| c.ores[0].windows[0].min_depth = -1),
        ("hosts", |c| {
            c.ores[3].windows[0].hosts.remove(0);
        }),
        ("nugget", |c| c.ores[1].nugget = None),
        ("nugget", |c| c.ores[0].nugget = c.ores[1].nugget.clone()),
        ("nugget", |c| {
            c.ores[1].nugget = Some("loose_granite".parse().unwrap())
        }),
        ("nugget", |c| c.ores[20].nugget = c.ores[0].nugget.clone()),
        ("host", |c| c.ores[20].block = "stone".parse().unwrap()),
        ("ores[20].block", |c| {
            c.ores[20].block = "absent_ore".parse().unwrap()
        }),
        ("size", |c| c.ores[20].windows[0].size = 27),
        ("size", |c| c.ores[11].windows[0].size = 33),
        ("size", |c| c.ores[20].windows[0].size = i32::MIN),
        ("half_height", |c| {
            c.ores[20].windows[0].half_height = Some(65)
        }),
        ("half_height", |c| {
            c.ores[10].windows[0].half_height = Some(1)
        }),
        ("thickness", |c| c.ores[10].windows[0].thickness = None),
        ("thickness", |c| c.ores[10].windows[0].thickness = Some(0)),
        ("thickness", |c| c.ores[10].windows[0].thickness = Some(9)),
        ("depth", |c| {
            c.geology.as_mut().unwrap().indicators.depth = 0
        }),
        ("depth", |c| {
            c.geology.as_mut().unwrap().indicators.depth = 33
        }),
        ("offset", |c| {
            c.geology.as_mut().unwrap().indicators.offset = -1
        }),
        ("offset", |c| {
            c.geology.as_mut().unwrap().indicators.offset = 4
        }),
        ("one_in", |c| {
            c.geology.as_mut().unwrap().indicators.one_in = 0
        }),
        ("cap", |c| c.geology.as_mut().unwrap().indicators.cap = 0),
        ("loose_one_in", |c| {
            c.geology.as_mut().unwrap().indicators.loose_one_in = 0
        }),
    ];
    for &(field, edit) in cases {
        let mut test = config.clone();
        edit(&mut test);
        let err = TerrainGenerator::new(test, &rules.blocks.0)
            .err()
            .expect(field)
            .to_string();
        assert!(err.contains(field), "{field}: {err}");
    }
}

/// Compile only the owned generator copy in key order and accept inclusive numeric limits.
#[test]
fn ore_config_preserves_source_order_and_limits() {
    let (rules, _) = pack();
    let mut raw: Value = serde_json::from_str(&rules.worldgen.0).unwrap();
    let ore = &mut raw["ores"][3];
    ore.as_object_mut().unwrap().remove("grade");
    ore["windows"].as_array_mut().unwrap().reverse();
    let mut config: WorldgenConfig = serde_json::from_value(raw).unwrap();
    assert_eq!(config.ores[3].windows[0].key, WindowKey::Deep);
    let clues = &mut config.geology.as_mut().unwrap().indicators;
    clues.depth = 1;
    clues.offset = 0;
    clues.one_in = 1;
    clues.cap = 1;
    clues.loose_one_in = 1;
    config.ores[20].salt = u32::MAX;
    config.ores[20].windows[0].size = 26;
    config.ores[20].windows[0].half_height = Some(64);
    config.ores[10].windows[0].thickness = Some(8);
    config.ores[11].windows[0].thickness = Some(1);
    let ore = &mut config.ores[3];
    let mut mountain = ore.windows[1].clone();
    mountain.key = WindowKey::Mountain;
    mountain.rarity = 6;
    ore.windows.push(mountain);
    let deep = &mut ore.windows[0];
    // The deepest window still inside the world height.
    let deepest = (ChunkPos::MAX_Y - ChunkPos::MIN_Y) * Chunk::SIZE - 1;
    deep.min_depth = deepest;
    deep.max_depth = deepest;
    deep.shape = ShapeKind::Pipe;
    deep.size = 8;
    deep.half_height = Some(1);
    deep.density = 1.;
    deep.rarity = 2;
    ore.windows[1].rarity = 3;
    ore.windows[1].size = 1;
    ore.windows[1].density = f64::MIN_POSITIVE;
    config.ores[0].salt = 0;
    config.ores[0].windows[0].rarity = u32::MAX;
    // These two windows use the entire probability interval exactly.
    for window in &mut config.ores[4].windows {
        window.rarity = 2;
    }
    config.ores.reverse();
    let g = TerrainGenerator::new(config.clone(), &rules.blocks.0).unwrap();
    assert!(
        g.config()
            .ores
            .iter()
            .map(|o| &o.block)
            .eq(config.ores.iter().map(|o| &o.block))
    );
    let ore = g.config().ores.iter().find(|o| o.salt == 1304).unwrap();
    let order: Vec<_> = ore.windows.iter().map(|w| w.key).collect();
    assert_eq!(
        order,
        [WindowKey::Normal, WindowKey::Mountain, WindowKey::Deep]
    );
    assert_eq!(ore.windows[2].reach(), 14);
    assert_eq!(g.config().ores[1].windows[0].reach(), 32);
}
