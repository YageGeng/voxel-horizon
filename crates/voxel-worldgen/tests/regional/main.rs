//! Rules that must continue to hold across changes to regional terrain and decorations.
// Exercise the same substrate through the public generator and horizon APIs.
mod geology;
// Exercise geological clues through the public generation and item registries.
mod indicators;
// Keep vein configuration and cave regression cases independently selectable.
mod ore_config;
mod ruins;
// World-scale height and habitat distributions for vertical tuning.
mod survey;
// Exercise vein ownership through public generation and both bounded caches.
mod veins;

use glam::IVec3;
use std::path::Path;
use voxel_assets::ContentRules;
use voxel_block::BlockId;
use voxel_chunk::{Chunk, ChunkPos, LocalPos};
use voxel_worldgen::{TerrainGenerator, WorldgenConfig};

/// TERRAIN_REVISION 14 fixture for the shipped seed. Recheck the lake and spillway
/// coordinates when the terrain changes. The outlet must remain one block deep.
#[test]
fn lake_has_a_shallow_spillway_above_the_river() {
    use voxel_worldgen::WaterBody;

    let (rules, config) = pack();
    let g = TerrainGenerator::new(config, &rules.blocks.0).unwrap();
    assert_eq!(g.water_at(-900, 406), Some((WaterBody::Lake, 202)));
    let mut outlets = 0;
    // Include the opposite bank, where weathering can lower a previously dry surface.
    for z in 350..=500 {
        for x in -1024..=-760 {
            let s = g.surface_at(x, z);
            let Some((WaterBody::Lake, level)) = s.water else {
                continue;
            };
            for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                let neighbor = g.surface_at(x + dx, z + dz);
                let top = neighbor.top();
                if top < level {
                    if (-980..=-965).contains(&x) && (450..=470).contains(&z) {
                        outlets += 1;
                    }
                    assert_eq!(
                        level - s.ground.max(top),
                        1,
                        "wall at {x}, {z}"
                    );
                }
            }
        }
    }
    assert!(outlets > 0, "the lake still drains into the valley");
}

/// This inland reservoir crosses a negative region boundary and two vertical slices.
#[test]
fn basin_spill_stays_level_across_independent_tiles() {
    let (rules, config) = pack();
    let lake = TerrainGenerator::new(config, &rules.blocks.0).unwrap();
    // TERRAIN_REVISION 14: this grid spans the region seam at x=-1024.
    for z in (568..=600).step_by(8) {
        for x in (-1104..=-976).step_by(8) {
            let surface = lake.surface_at(x, z);
            assert_eq!(
                surface.water,
                Some((voxel_worldgen::WaterBody::Lake, 198))
            );
            assert!(surface.ground < 198);
        }
    }
    // The deepest pocket straddles the tile seam at x=-1088, and its water
    // fills both sides of the slice seam at y=192 up to the shared level.
    for x in [-1089, -1088] {
        for y in [191, 192, 198, 199] {
            let (pos, local) = ChunkPos::from_world(IVec3::new(x, y, 632));
            let state = lake.generate(pos).get(local);
            if y <= 198 {
                assert_eq!(
                    rules.blocks.0.block_of(state).name,
                    *lake.config().blocks.water.as_ref().unwrap()
                );
            } else {
                assert_eq!(state, BlockId::AIR);
            }
        }
    }
}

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

/// Even the widest tunnels must leave the roof and topsoil intact.
#[test]
fn caves_stay_under_the_surface() {
    let (rules, mut config) = pack();
    let registry = &rules.blocks.0;
    config.height_spline = vec![[-1., 24.], [1., 24.]];
    config.continent_frequency = 0.;
    config.mountain_frequency = 0.;
    config.detail_frequency = 0.;
    config.cave_threshold = 1.;
    config.cave_min_depth = 8;
    // The flat plain lies 24 blocks above sea level; keep the minimum roof solid.
    let ground = config.sea_level.unwrap() + 24;
    let roof = ground - config.cave_min_depth;
    // Isolate the cave roof from the independent solid-rock replacement pass.
    config.ores.clear();
    let g = TerrainGenerator::new(config, registry).expect("caves");
    let mut air = 0;
    for layer in 1..=5 {
        let pos = ChunkPos(IVec3::Y * layer);
        let chunk = g.generate(pos);
        for index in 0..Chunk::VOLUME {
            let local = LocalPos::from_index(index).expect("in bounds");
            let y = pos.origin().y + local.as_ivec3().y;
            let id = chunk.get(local);
            if (roof..=ground).contains(&y) {
                assert!(registry.state(id).solid);
            }
            if y < roof && id == BlockId::AIR {
                air += 1;
            }
        }
    }
    assert!(air > 0);
}

/// Former branch sites may contain native plants or geological clues, never legacy debris.
#[test]
fn regional_surfaces_do_not_scatter_legacy_items() {
    let (rules, mut config) = pack();
    let registry = &rules.blocks.0;
    config.seed = 65;
    let terrain =
        TerrainGenerator::new(config, registry).expect("shipping pack");
    // Include the two former fallen branches and the forest canopy in the same chunk.
    let pos = ChunkPos(IVec3::new(3, 5, -16));
    let chunk = terrain.generate(pos);
    let mut trees = 0;
    let mut plants = 0;
    for index in 0..Chunk::VOLUME {
        let p = LocalPos::from_index(index).expect("in bounds");
        let id = chunk.get(p);
        plants += usize::from(registry.property(id, "source_sprite").is_some());
        trees += usize::from(
            terrain
                .config()
                .blocks
                .woodland
                .values()
                .any(|pair| registry.block_of(id).name == pair.log),
        );
    }
    assert!(trees > 0 && plants > 0);
    let clues = indicators::states(terrain.config(), registry);
    // TERRAIN_REVISION 14: both former branch sites rest on ground at 163.
    for cell in [IVec3::new(118, 164, -499), IVec3::new(110, 164, -493)] {
        let (column, local) = ChunkPos::from_world(cell);
        assert_eq!(column, pos);
        let id = chunk.get(local);
        // A source_sprite property alone also matches the retired cave minerals.
        let native = matches!(
            registry.property(id, "source_sprite"),
            Some(
                "ShortGrass"
                    | "MediumGrass"
                    | "LongGrass"
                    | "Fern"
                    | "LeafyPlant"
                    | "BlueFlower"
                    | "PinkFlower"
                    | "PurpleFlower"
                    | "RedFlower"
                    | "WhiteFlower"
                    | "YellowFlower"
                    | "Blueberry"
                    | "LingonBerry"
            )
        );
        assert!(
            id == BlockId::AIR || native || clues.contains(&id),
            "unexpected {} at {cell}",
            registry.state_name(id)
        );
    }
}

/// A custom pack can replace a surface by a connecting block without scanning ordinary palettes.
#[test]
fn configured_surfaces_collect_exact_connection_candidates() {
    let (rules, mut config) = pack();
    let registry = &rules.blocks.0;
    config.blocks.snow = "horizon:oak_fence".parse().expect("role");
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
