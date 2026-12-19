//! Material and pack contracts at the public regional generator boundary.
use super::pack;
use glam::IVec3;
use voxel_chunk::ChunkPos;
use voxel_worldgen::{
    Biome, Rock, TerrainGenerator, WaterBody, WorldgenConfig,
};

/// Shipped river and beach deposits use one rock through the whole former sand layer.
#[test]
fn geology_river_and_beach_gravel_follows_buried_rock() {
    let (rules, mut config) = pack();
    config.ores.clear();
    config.cave_threshold = 0.;
    let blocks = &rules.blocks.0;
    let g = TerrainGenerator::new(config, blocks).unwrap();
    for (x, z, biome, ground, water, thickness) in [
        // TERRAIN_REVISION 14 sites: a wet riverbed and a dry beach.
        (
            1313,
            -1262,
            Biome::RiverValley,
            159,
            Some((WaterBody::River, 160)),
            6,
        ),
        (-4720, -5104, Biome::Beach, 128, None, 5),
    ] {
        let (terrain, actual) = g.habitat_at(x, z);
        assert_eq!(
            (actual, terrain.ground, terrain.water),
            (biome, ground, water)
        );
        let material = |depth| {
            let (pos, local) =
                ChunkPos::from_world(IVec3::new(x, ground - depth, z));
            blocks.block_of(g.generate(pos).get(local)).name.path()
        };
        let rock = material(thickness)
            .strip_suffix("_raw")
            .expect("local raw rock");
        let gravel = format!("{rock}_gravel");
        for depth in 0..thickness {
            assert_eq!(material(depth), gravel, "{biome:?} depth {depth}");
        }
    }
}

/// Check the shared material indices, pack names and untinted display samples against the catalog.
#[test]
fn geology_rock_keys_colors_and_defaults() {
    let (rules, config) = pack();
    let geology = config.geology.as_ref().unwrap();
    assert_eq!(config.blocks.stone.to_string(), "horizon:granite_raw");
    assert_eq!(geology.namespace, "horizon");
    assert_eq!(
        (
            geology.province_size,
            geology.site_jitter,
            geology.border_warp
        ),
        (320, 80, 32)
    );
    assert_eq!(geology.top_thickness, [10, 25]);
    assert_eq!(geology.middle_thickness, [20, 50]);
    assert_eq!(geology.mountain_above_sea, 81);
    let clues = &geology.indicators;
    assert_eq!(
        (
            clues.depth,
            clues.offset,
            clues.one_in,
            clues.cap,
            clues.loose_one_in
        ),
        (16, 3, 14, 12, 160)
    );
    for (index, (key, color)) in [
        ("limestone", 0xBDB69Cu32),
        ("shale", 0x706C65),
        ("sandstone", 0xC69C69),
        ("slate", 0x596572),
        ("marble", 0xDAD6CD),
        ("gneiss", 0x918780),
        ("granite", 0xAC8D85),
        ("basalt", 0x46484D),
        ("andesite", 0x818787),
    ]
    .into_iter()
    .enumerate()
    {
        let rock = Rock::try_from(key).unwrap();
        assert_eq!(rock, Rock::ALL[index]);
        assert_eq!(rock as usize, index);
        assert_eq!(rock.key(), key);
        assert_eq!(rock.srgb(), color.to_be_bytes()[1..]);
        assert!(
            rules
                .blocks
                .0
                .state_by_name(&format!("{key}_raw"))
                .is_some()
        );
    }
    for invalid in ["Granite", "granite_raw", "horizon:granite", "stone", ""] {
        assert_eq!(Rock::try_from(invalid), Err(()));
    }
}

/// Reject malformed province lattices, ranges and roles before any worker builds a region.
#[test]
fn geology_rejects_invalid_settings() {
    use serde_json::json;
    let (rules, mut config) = pack();
    let blocks = &rules.blocks.0;
    let source: serde_json::Value =
        serde_json::from_str(&rules.worldgen.0).unwrap();
    // The thickest shipped top layer plus the deepest middle layer may fill
    // the whole world height, but not one block more.
    let height = (ChunkPos::MAX_Y - ChunkPos::MIN_Y) * voxel_chunk::Chunk::SIZE;
    let deepest = height - config.geology.as_ref().unwrap().top_thickness[1];
    for (key, value) in [
        ("province_size", json!(0)),
        ("province_size", json!(-2)),
        ("province_size", json!(319)),
        ("site_jitter", json!(-1)),
        ("site_jitter", json!(81)),
        ("border_warp", json!(-1)),
        ("border_warp", json!(41)),
        ("top_thickness", json!([0, 3])),
        ("top_thickness", json!([55, 50])),
        ("middle_thickness", json!([-1, 3])),
        ("middle_thickness", json!([100, 99])),
        ("middle_thickness", json!([1, deepest + 1])),
        ("middle_thickness", json!([1, i32::MAX])),
        ("namespace", json!("")),
        ("namespace", json!("bad:prefix")),
    ] {
        let mut raw = source.clone();
        raw["geology"][key] = value;
        let cfg: WorldgenConfig = serde_json::from_value(raw).unwrap();
        let error = TerrainGenerator::new(cfg, blocks).err().expect(key);
        assert!(error.to_string().contains(key), "{error}");
    }
    for (key, invalid) in [
        ("mountain", json!([["basalt", "gneiss", "granite"]])),
        (
            "craton",
            json!([["gneiss", "granite"], ["marble", "granite", "granite"]]),
        ),
        (
            "basin",
            json!([
                ["sandstone", "gneiss", "granite"],
                ["shale", "slate", "granite"],
                ["unknown", "marble", "granite"]
            ]),
        ),
    ] {
        let mut raw = source.clone();
        raw["geology"][key] = invalid;
        serde_json::from_value::<WorldgenConfig>(raw).expect_err(key);
    }
    let geology = config.geology.as_mut().unwrap();
    geology.border_warp = 40;
    geology.middle_thickness = [deepest, deepest];
    TerrainGenerator::new(config.clone(), blocks)
        .expect("inclusive world height and warp limit");
    config.geology.as_mut().unwrap().namespace = "missing".into();
    let error = TerrainGenerator::new(config, blocks)
        .err()
        .expect("unbound rock");
    assert!(
        error.to_string().contains("missing:limestone_raw"),
        "{error}"
    );
}

/// A geology-free pack keeps the former sand beds and its own single underground block.
#[test]
fn geology_single_rock_pack_keeps_sand() {
    let (rules, mut config) = pack();
    config.ores.clear();
    config.geology = None;
    config.blocks.stone = "stone".parse().unwrap();
    config.cave_threshold = 0.;
    let blocks = &rules.blocks.0;
    let g = TerrainGenerator::new(config, blocks).unwrap();
    for (x, z, depth) in [(1313, -1262, 6), (-4720, -5104, 5)] {
        let ground = g.surface_height(x, z);
        for d in 0..=depth {
            let (pos, local) =
                ChunkPos::from_world(IVec3::new(x, ground - d, z));
            let expected = if d < depth { "veloren_sand" } else { "stone" };
            assert_eq!(
                blocks.block_of(g.generate(pos).get(local)).name.path(),
                expected
            );
        }
        let floor = ChunkPos::MIN_Y * voxel_chunk::Chunk::SIZE;
        let bottom = ChunkPos::from_world(IVec3::new(x, floor, z)).0;
        assert_eq!(g.generate(bottom).uniform(), blocks.state_by_name("stone"));
    }
}

/// Bake real partial cubes and loose states to catch a binder that checks names alone.
#[test]
fn geology_requires_full_blocks_and_selectable_loose_rocks() {
    use std::collections::{BTreeMap, HashMap};
    use voxel_block::{
        BlockDataFile, BlockStateFile, FromJson, ModelFile, RegistryBuilder,
    };

    let mut config: WorldgenConfig =
        serde_json::from_str(include_str!("../fixtures/flat.json")).unwrap();
    config.ores.clear();
    config.geology = pack().1.geology;
    config.sea_level = None;
    config.blocks.water = None;
    // Remove unrelated material dependencies so an incomplete registry reaches the rock checks.
    for role in [
        &mut config.blocks.grass,
        &mut config.blocks.dirt,
        &mut config.blocks.stone,
        &mut config.blocks.sand,
        &mut config.blocks.snow,
    ] {
        *role = "air".parse().unwrap();
    }
    let models = HashMap::from([
        (
            "block/cube".parse().unwrap(),
            ModelFile::from_json(
                r#"{"elements":[{"from":[0,0,0],"to":[16,16,16],"faces":{}}]}"#,
            )
            .unwrap(),
        ),
        (
            "block/slab".parse().unwrap(),
            ModelFile::from_json(
                r#"{"elements":[{"from":[0,0,0],"to":[16,8,16],"faces":{}}]}"#,
            )
            .unwrap(),
        ),
    ]);
    for (fault, solid, selectable, slab) in [
        ("limestone_raw", true, true, true),
        ("limestone_gravel", false, true, false),
        ("loose_limestone", true, true, false),
        ("loose_limestone", false, false, false),
    ] {
        let mut states = BTreeMap::new();
        let mut data = BTreeMap::new();
        for key in ["limestone_raw", "limestone_gravel", "loose_limestone"] {
            let model = if key == fault && slab { "slab" } else { "cube" };
            let solid = if key == fault {
                solid
            } else {
                !key.starts_with("loose_")
            };
            let selectable = key != fault || selectable;
            states.insert(
                key.parse().unwrap(),
                BlockStateFile::from_json(&format!(
                    r#"{{"variants":{{"":{{"model":"block/{model}"}}}}}}"#
                ))
                .unwrap(),
            );
            data.insert(key.parse().unwrap(), BlockDataFile::from_json(&format!(
                r#"{{"solid":{solid},"selectable":{selectable},"render_layer":"opaque"}}"#)).unwrap());
        }
        let blocks = RegistryBuilder::builder()
            .states(&states)
            .data(&data)
            .models(&models)
            .textures(&Default::default())
            .tags(&Default::default())
            .build()
            .build()
            .unwrap();
        let error = TerrainGenerator::new(config.clone(), &blocks)
            .err()
            .expect(fault);
        assert!(error.to_string().contains(fault), "{error}");
    }
}

/// Restrict gravel to the two intended habitats while preserving shorelines, snow and ice.
#[test]
fn geology_other_covers_and_water_levels_stay_intact() {
    use Biome::*;
    use WaterBody::{Lake as LakeWater, Ocean};
    let (rules, mut config) = pack();
    config.ores.clear();
    config.cave_threshold = 0.;
    let blocks = &rules.blocks.0;
    let g = TerrainGenerator::new(config, blocks).unwrap();
    for (x, z, biome, ground, water, name) in [
        // TERRAIN_REVISION 14 grounds; the dry river bank keeps its grass.
        (-933, 558, RiverValley, 197, None, "veloren_grass"),
        (-4032, -5120, Desert, 133, None, "veloren_sand"),
        (
            4528,
            -4784,
            Lake,
            142,
            Some((LakeWater, 144)),
            "veloren_sand",
        ),
        (
            -4864,
            -5120,
            ShallowOcean,
            121,
            Some((Ocean, 128)),
            "veloren_sand",
        ),
        (
            -96,
            -5072,
            CoralReef,
            120,
            Some((Ocean, 128)),
            "veloren_sand",
        ),
        (-224, -4656, RockyMountain, 268, None, "andesite_raw"),
        (-5104, -4752, Snowy, 142, None, "veloren_snow"),
        (4704, -5120, IceCap, 328, None, "veloren_ice"),
        (-4384, 256, Glacier, 350, None, "veloren_ice"),
    ] {
        let (terrain, actual) = g.habitat_at(x, z);
        assert_eq!(
            (actual, terrain.ground, terrain.water),
            (biome, ground, water)
        );
        let (pos, local) = ChunkPos::from_world(IVec3::new(x, ground, z));
        assert_eq!(
            blocks.block_of(g.generate(pos).get(local)).name.path(),
            name,
            "{biome:?}"
        );
    }
}

/// Neither shared horizon grid may substitute fallback granite or sand for visible geology.
#[test]
fn geology_distant_cliff_and_beach_match_near_materials() {
    use glam::IVec2;
    use voxel_worldgen::{DistantResolution, DistantTile};
    let (rules, mut config) = pack();
    config.ores.clear();
    let blocks = &rules.blocks.0;
    let g = TerrainGenerator::new(config, blocks).unwrap();
    for (x, z, name) in [
        (-224, -4656, "andesite_raw"),
        (-4720, -5104, "shale_gravel"),
    ] {
        let p = IVec2::new(x, z);
        let key = p.div_euclid(IVec2::splat(DistantTile::SIZE));
        let ground = g.surface_height(x, z);
        let (owner, local) = ChunkPos::from_world(IVec3::new(x, ground, z));
        let id = blocks.state_by_name(name).unwrap();
        for resolution in [DistantResolution::Coarse, DistantResolution::Fine] {
            let tile = g.sample_horizon(key, resolution).unwrap();
            let index =
                ((p - key * DistantTile::SIZE) / resolution.step()).as_uvec2();
            let point = tile.points
                [index.y as usize * resolution.side() + index.x as usize];
            assert_eq!((point.height, point.state), (ground, id));
            assert!(!point.stratified);
            assert!(g.resident_tile((owner.0.x, owner.0.z)).is_none());
        }
        assert_eq!(g.generate(owner).get(local), id);
    }
}
