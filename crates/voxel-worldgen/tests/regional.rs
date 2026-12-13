//! Rules that must continue to hold across changes to regional terrain and decorations.
use glam::IVec3;
use std::path::Path;
use voxel_assets::ContentRules;
use voxel_block::BlockId;
use voxel_chunk::{Chunk, ChunkPos, LocalPos};
use voxel_worldgen::{TerrainGenerator, WorldgenConfig};

/// Read real state IDs and the world's shipped rules without linking a client renderer.
fn pack() -> (ContentRules, WorldgenConfig) {
    let rules = ContentRules::load_dir(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/content"),
    )
    .expect("load pack");
    let config =
        serde_json::from_str(&rules.worldgen.0).expect("load settings");
    (rules, config)
}

/// Reordering non-overlapping ore bands must not reroll features or open holes in the topsoil.
#[test]
fn minerals_stay_inside_their_bands_and_caves_under_the_surface() {
    let (rules, mut config) = pack();
    let registry = &rules.blocks.0;
    config.height_spline = vec![[-1., 24.], [1., 24.]];
    config.continent_frequency = 0.;
    config.mountain_frequency = 0.;
    config.detail_frequency = 0.;
    config.cave_threshold = 1.;
    config.cave_min_depth = 8;
    let [coal, iron] = config.ores.as_mut_slice() else {
        panic!("two shipped ores")
    };
    coal.chance = 1.;
    coal.max_y = 100;
    iron.chance = 1.;
    iron.min_y = 101;
    let g = TerrainGenerator::new(config.clone(), registry).expect("bands");
    config.ores.reverse();
    let reversed =
        TerrainGenerator::new(config.clone(), registry).expect("reversed");
    let mut minerals = 0;
    let mut air = 0;
    for layer in 1..=5 {
        let pos = ChunkPos(IVec3::Y * layer);
        let chunk = g.generate(pos);
        assert_eq!(chunk, reversed.generate(pos));
        for index in 0..Chunk::VOLUME {
            let local = LocalPos::from_index(index).expect("in bounds");
            let y = pos.origin().y + local.as_ivec3().y;
            let id = chunk.get(local);
            if (155..=163).contains(&y) {
                assert!(registry.state(id).solid);
            }
            if y < 155 && id == BlockId::AIR {
                air += 1;
            }
            for rule in &config.ores {
                if registry.block_of(id).name == rule.block {
                    assert!((rule.min_y..=rule.max_y).contains(&y));
                    minerals += 1;
                }
            }
        }
    }
    assert!(air > 0 && minerals > 0);
}

/// Validate grounded pickups and ensure removing their roles leaves trees and ground unchanged.
#[test]
fn optional_pickups_have_support_and_do_not_move_trees() {
    let (rules, mut config) = pack();
    config.seed = 65;
    let registry = &rules.blocks.0;
    let g =
        TerrainGenerator::new(config.clone(), registry).expect("shipping pack");
    config.blocks.pickups = None;
    let plain =
        TerrainGenerator::new(config, registry).expect("without pickups");
    // Follow the woodland surface even when relief changes its vertical slice.
    let pos = ChunkPos(IVec3::new(
        3,
        g.surface_height(108, -499).div_euclid(Chunk::SIZE),
        -16,
    ));
    let a = g.generate(pos);
    let b = plain.generate(pos);
    let mut pickups = 0;
    let mut trees = 0;
    for index in 0..Chunk::VOLUME {
        let p = LocalPos::from_index(index).expect("in bounds");
        let id = a.get(p);
        let at = pos.origin() + p.as_ivec3();
        if registry.is_loose(id) {
            pickups += 1;
            let surface = g.surface_at(at.x, at.z);
            assert_eq!(surface.ground + 1, at.y);
            assert!(surface.water.is_none());
            assert!(!registry.is_loose(b.get(p)));
        } else if registry.block_of(id).name == g.config().blocks.log {
            trees += 1;
            assert_eq!(id, b.get(p));
        }
    }
    assert!(pickups > 0 && trees > 0);
}

/// A custom pack can replace a surface by a connecting block without scanning ordinary palettes.
#[test]
fn configured_surfaces_collect_exact_connection_candidates() {
    let (rules, mut config) = pack();
    let registry = &rules.blocks.0;
    config.blocks.snow = "horizon:fence".parse().expect("role");
    config.snow_line = i32::MIN;
    config.tree_chance = 0.;
    config.detail_frequency = 0.;
    config.mountain_frequency = 0.;
    config.height_spline = vec![[-1., 16.], [1., 16.]];
    let g = TerrainGenerator::new(config, registry).expect("fence terrain");
    let (chunk, sites) = g.generate_with_connections(ChunkPos(IVec3::Y * 4));
    assert_eq!(sites.len(), 1024);
    assert!(
        sites
            .iter()
            .all(|&p| registry.has_connections(chunk.get(p)))
    );
}

/// Repeated cold generation must be deterministic, while a changed seed must alter relief.
#[test]
fn seed_changes_terrain_but_never_fills_the_sky() {
    let (rules, mut config) = pack();
    let g = TerrainGenerator::new(config.clone(), &rules.blocks.0)
        .expect("terrain");
    config.seed += 1;
    let other =
        TerrainGenerator::new(config, &rules.blocks.0).expect("second terrain");
    let mut changed = false;
    for x in [-513, -1, 0, 512, 1030] {
        let surface = g.surface_at(x, 5);
        changed |= surface != other.surface_at(x, 5);
        let sky = ChunkPos::from_world(IVec3::new(
            x,
            ChunkPos::MAX_Y * Chunk::SIZE - 1,
            5,
        ))
        .0;
        assert_eq!(g.generate(sky).uniform(), Some(BlockId::AIR));
    }
    assert!(changed);
}

/// Invalid pack references and degenerate height curves fail before workers start.
#[test]
fn invalid_palette_and_curve_fail_at_load() {
    let (rules, mut config) = pack();
    let registry = &rules.blocks.0;
    config.blocks.stone = "horizon:no_such_rock".parse().expect("valid name");
    assert!(
        TerrainGenerator::new(config.clone(), registry)
            .err()
            .expect("unknown role")
            .to_string()
            .contains("horizon:no_such_rock")
    );
    config.height_spline = vec![[1., 3.], [1., 5.]];
    assert!(
        TerrainGenerator::new(config, registry)
            .err()
            .expect("invalid curve")
            .to_string()
            .contains("height spline")
    );
}
