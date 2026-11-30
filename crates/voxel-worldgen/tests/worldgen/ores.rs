use glam::IVec3;
use std::collections::HashSet;
use voxel_block::FromJson;
use voxel_chunk::{Chunk, ChunkPos, LocalPos};
use voxel_worldgen::{TerrainGenerator, WorldgenConfig};

use super::common::{
    CONFIG, World, block_at, generator_with_seed, name_of, registry,
};

/// Ore replacement depends on the rock stratum even if a deposit uses the stone block.
#[test]
fn ore_leaves_stone_mapped_sediment_intact() {
    let registry = registry();
    let mut config = WorldgenConfig::from_json(CONFIG).unwrap();
    config.blocks.gravel = Some(config.blocks.stone.clone());
    config.ores.first_mut().unwrap().chance = 1.;
    config.cave_threshold = 0.;

    let generator = TerrainGenerator::new(config, &registry).unwrap();
    let ground = IVec3::new(32, 38, -26);
    let (pos, _) = ChunkPos::from_world(ground);
    let chunk = generator.generate(pos);
    for (depth, expected) in [(0, "stone"), (3, "stone"), (4, "coal_ore")] {
        let (owner, local) = ChunkPos::from_world(ground - IVec3::Y * depth);
        assert_eq!(owner, pos);
        assert_eq!(
            name_of(&registry, chunk.get(local)),
            expected,
            "depth {depth}"
        );
    }
}

/// Inserting an inactive rule leaves every existing deposit in the same cell.
#[test]
fn disabled_ore_does_not_move_other_deposits() {
    let registry = registry();
    let mut source: serde_json::Value = serde_json::from_str(CONFIG).unwrap();
    // Legacy rules also have a stable identity when their salt is omitted.
    for ore in source["ores"].as_array_mut().unwrap() {
        ore.as_object_mut().unwrap().remove("salt");
    }
    let mut config: WorldgenConfig = serde_json::from_value(source).unwrap();
    let generate = |config: &WorldgenConfig| {
        TerrainGenerator::new(config.clone(), &registry)
            .unwrap()
            .generate(ChunkPos(IVec3::NEG_Y))
    };
    let before = generate(&config);
    let mut disabled = config.ores.first().unwrap().clone();
    disabled.chance = 0.;
    config.ores.insert(0, disabled);
    let after = generate(&config);
    for local in (0..Chunk::VOLUME).filter_map(LocalPos::from_index) {
        assert_eq!(after.get(local), before.get(local), "{local:?}");
    }
}

/// Both shipped ore rules retain sample locations from the original pack.
#[test]
fn bundled_ores_keep_original_placements() {
    let registry = registry();
    let mut config = WorldgenConfig::from_json(CONFIG).unwrap();
    config.cave_threshold = 0.;
    let generator = TerrainGenerator::new(config, &registry).unwrap();
    for (x, ore) in [(11, "coal_ore"), (-70, "iron_ore")] {
        let cell = IVec3::new(x, -10, -17);
        assert_eq!(
            name_of(&registry, block_at(&generator, cell)),
            ore,
            "{cell}"
        );
    }
}

/// Each ore keeps its own rolls, with the first matching rule winning a collision.
#[test]
fn ore_order_only_breaks_ties() {
    let registry = registry();
    let mut config = WorldgenConfig::from_json(CONFIG).unwrap();
    config.cave_threshold = 0.;
    let mut rules = config.ores.clone().into_iter();
    let mut coal = rules.next().unwrap();
    let mut iron = rules.next().unwrap();
    coal.chance = 0.5;
    iron.chance = 0.5;
    let mut generator = |rules| {
        config.ores = rules;

        TerrainGenerator::new(config.clone(), &registry).unwrap()
    };
    let only_coal = generator(vec![coal.clone()]);
    let only_iron = generator(vec![iron.clone()]);
    let coal_first = generator(vec![coal.clone(), iron.clone()]);
    let iron_first = generator(vec![iron, coal]);
    let (mut coal_world, mut iron_world, mut coal_priority, mut iron_priority) = (
        World::from(&only_coal),
        World::from(&only_iron),
        World::from(&coal_first),
        World::from(&iron_first),
    );
    let stone =
        registry.default_state(registry.block_by_name("stone").unwrap());
    let mut observed = HashSet::new();
    for x in -64..64 {
        let cell = IVec3::new(x, -10, -17);
        let coal = coal_world.block(cell);
        let iron = iron_world.block(cell);
        observed.insert((coal != stone, iron != stone));
        assert_eq!(
            coal_priority.block(cell),
            if coal != stone { coal } else { iron },
            "{cell}"
        );
        assert_eq!(
            iron_priority.block(cell),
            if iron != stone { iron } else { coal },
            "{cell}"
        );
    }
    assert_eq!(observed.len(), 4, "both solo and overlapping deposits");
}

/// Packs can pin the name-derived stream or opt into independent samples of the same ore.
#[test]
fn explicit_salts_separate_rules_for_the_same_ore() {
    let registry = registry();
    let samples = |salt| {
        let mut config = WorldgenConfig::from_json(CONFIG).unwrap();
        config.cave_threshold = 0.;
        config.ores.truncate(1);
        let ore = config.ores.first_mut().unwrap();
        ore.salt = salt;
        ore.chance = 0.5;

        let generator = TerrainGenerator::new(config, &registry).unwrap();
        let mut world = World::from(&generator);
        (-32..32)
            .map(|z| world.block(IVec3::new(3, -17, z)))
            .collect::<Vec<_>>()
    };
    // The FNV-1a value of "horizon:coal_ore" pins this pack's implicit stream.
    assert_eq!(samples(None), samples(Some(0xa7ab_65ba)));
    assert_ne!(samples(Some(12)), samples(Some(13)));
}

/// Ores only replace stone in range.
#[test]
fn ores_only_replace_stone_in_range() {
    let (g, r) = generator_with_seed(9);
    let mut iron_too_high = 0;
    let mut ores = 0;
    for cy in -2..2 {
        let pos = ChunkPos(IVec3::new(0, cy, 0));
        let chunk = g.generate(pos);
        for y in 0..32u32 {
            for z in 0..32u32 {
                for x in 0..32u32 {
                    let local = voxel_chunk::LocalPos::new(x, y, z).unwrap();
                    let id = chunk.get(local);
                    let name = name_of(&r, id);
                    if name.ends_with("_ore") {
                        ores += 1;
                        let world = pos.origin() + local.as_ivec3();
                        let h = g.surface_height(world.x, world.z);
                        assert!(world.y < h - 3, "ore in soil at {world}");
                        if name == "iron_ore" && world.y > 60 {
                            iron_too_high += 1;
                        }
                    }
                }
            }
        }
    }
    assert!(ores > 0);
    assert_eq!(iron_too_high, 0);
}

/// Unknown ore reports field.
#[test]
fn unknown_ore_reports_field() {
    let mut config: WorldgenConfig = WorldgenConfig::from_json(CONFIG).unwrap();
    let disabled = config.ores.get_mut(1).expect("bundled iron rule");
    disabled.chance = 0.;
    disabled.block = "gold_ore".parse().unwrap();
    let err = TerrainGenerator::new(config, &registry())
        .err()
        .expect("invalid block");
    assert_eq!(
        err.to_string(),
        "worldgen field `ores[1]`: unknown block `horizon:gold_ore`"
    );
}
