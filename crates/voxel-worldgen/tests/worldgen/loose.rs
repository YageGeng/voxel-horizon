//! Loose stones on the surface: rocks on any dry ground, flint only by the water, in small
//! seeded clusters that stay inside their 8×8 cells.
use glam::IVec3;
use voxel_block::BlockRegistry;
use voxel_worldgen::TerrainGenerator;

use super::common::{
    REFERENCE_SEED, World, block_at, name_of, registry, settings,
};

/// The tested area: 256×256 columns around a known shore.
const AREA: [std::ops::Range<i32>; 2] = [-1262..-1006, -434..-178];

/// Covers a rock may lie on.
const COVERS: [&str; 4] = ["grass", "snowy_grass", "sand", "snow"];

/// One generated stone: its kind, cell and the block under it.
struct Stone {
    kind: &'static str,
    cell: IVec3,
    ground: String,
}

/// Every rock and flint in the columns of `xs`×`zs`, with what lies under each.
fn stones(
    g: &TerrainGenerator,
    r: &BlockRegistry,
    [xs, zs]: [std::ops::Range<i32>; 2],
) -> Vec<Stone> {
    let mut world = World::from(g);
    let mut out = Vec::new();
    for z in zs {
        for x in xs.clone() {
            let ground = g.surface_at(x, z).ground;
            let cell = IVec3::new(x, ground + 1, z);
            let kind = match name_of(r, world.block(cell)) {
                "rock" => "rock",
                "flint" => "flint",
                _ => continue,
            };
            let below = name_of(r, world.block(cell - IVec3::Y)).to_owned();
            out.push(Stone {
                kind,
                cell,
                ground: below,
            });
        }
    }
    out
}

/// The shipped generator at the reference seed and its registry.
fn generator() -> (TerrainGenerator, BlockRegistry) {
    let r = registry();
    (
        TerrainGenerator::new(settings(REFERENCE_SEED), &r)
            .expect("shipped worldgen settings"),
        r,
    )
}

/// Two generators with one seed scatter the same stones.
#[test]
fn stones_are_seeded() {
    let (g, r) = generator();
    let again = TerrainGenerator::new(settings(REFERENCE_SEED), &r).unwrap();
    let place = |g| {
        stones(g, &r, AREA)
            .into_iter()
            .map(|s| (s.kind, s.cell))
            .collect::<Vec<_>>()
    };
    let first = place(&g);
    assert!(!first.is_empty());
    assert_eq!(first, place(&again));
}

/// Rocks lie on grass, snowy grass, sand or snow, and on more than one of them.
#[test]
fn rocks_on_every_dry_cover() {
    let (g, r) = generator();
    let rocks: Vec<_> = stones(&g, &r, AREA)
        .into_iter()
        .filter(|s| s.kind == "rock")
        .collect();
    for rock in &rocks {
        assert!(
            COVERS.contains(&rock.ground.as_str()),
            "{} on {}",
            rock.cell,
            rock.ground
        );
    }
    let covers: std::collections::BTreeSet<_> =
        rocks.iter().map(|s| s.ground.as_str()).collect();
    assert!(covers.len() >= 2, "{covers:?}");
    let snowy = stones(&g, &r, SNOW);
    assert!(
        snowy.iter().any(|s| s.kind == "rock"
            && matches!(s.ground.as_str(), "snow" | "snowy_grass")),
        "a rock on snow"
    );
}

/// A snowy mountain top of the reference world, found by scanning high ground.
const SNOW: [std::ops::Range<i32>; 2] = [512..576, 2304..2368];

/// Over fully dry 32×32 tiles, rocks average six to twelve per tile.
#[test]
fn rock_density() {
    let (g, r) = generator();
    let mut world = World::from(&g);
    let rocks = stones(&g, &r, AREA);
    let [xs, zs] = AREA;
    let mut tiles = Vec::new();
    for tz in (zs.start..zs.end).step_by(32) {
        for tx in (xs.start..xs.end).step_by(32) {
            let dry = (tz..tz + 32).all(|z| {
                (tx..tx + 32).all(|x| {
                    let surface = g.surface_at(x, z);
                    let top = world.block(IVec3::new(x, surface.ground, z));
                    surface.water.is_none()
                        && COVERS.contains(&name_of(&r, top))
                })
            });
            if dry {
                tiles.push(
                    rocks
                        .iter()
                        .filter(|s| {
                            s.kind == "rock"
                                && (tx..tx + 32).contains(&s.cell.x)
                                && (tz..tz + 32).contains(&s.cell.z)
                        })
                        .count(),
                );
            }
        }
    }
    assert!(tiles.len() >= 4, "{} dry tiles", tiles.len());
    let mean = tiles.iter().sum::<usize>() as f32 / tiles.len() as f32;
    assert!(
        (6.0..=12.0).contains(&mean),
        "{mean} rocks per tile over {tiles:?}"
    );
}

/// Flint lies only by the water, which the area's shore provides.
#[test]
fn flint_only_by_water() {
    // Measured over this area: the farthest flint lies four columns from water.
    const REACH: i32 = 5;
    let (g, r) = generator();
    let flint: Vec<_> = stones(&g, &r, AREA)
        .into_iter()
        .filter(|s| s.kind == "flint")
        .collect();
    assert!(!flint.is_empty());
    for stone in &flint {
        let wet = (-REACH..=REACH).any(|dz| {
            (-REACH..=REACH).any(|dx| {
                let n = g.surface_at(stone.cell.x + dx, stone.cell.z + dz);
                n.water.is_some_and(|(_, level)| level > n.ground)
            })
        });
        assert!(wet, "flint at {} far from water", stone.cell);
    }
}

/// Every stone lies one to six columns into its 8×8 cell, so clusters never meet.
#[test]
fn stones_stay_inside_their_cell() {
    let (g, r) = generator();
    for stone in stones(&g, &r, AREA) {
        let within = |v: i32| (1..=6).contains(&v.rem_euclid(8));
        assert!(
            within(stone.cell.x) && within(stone.cell.z),
            "{}",
            stone.cell
        );
    }
}

/// Stones never stand in water or over nothing.
#[test]
fn no_stones_in_water_or_midair() {
    let (g, r) = generator();
    for stone in stones(&g, &r, AREA) {
        let surface = g.surface_at(stone.cell.x, stone.cell.z);
        assert!(
            surface.water.is_none_or(|(_, level)| level < stone.cell.y),
            "{} under water",
            stone.cell
        );
        assert_ne!(stone.ground, "air", "{}", stone.cell);
    }
}

/// A shared block ID does not give fallen wood the stone priority of flowers or reeds.
#[test]
fn stone_priority_follows_the_generated_habitat_role() {
    let r = registry();
    let mut config = settings(REFERENCE_SEED);
    let stones = config.loose.as_mut().unwrap();
    stones.rock_chance = 1.;
    stones.flint_chance = 1.;
    // Inspect three known intersections of a stone cluster and a habitat site.
    let cells = [
        IVec3::new(732, 61, 2354),
        IVec3::new(669, 81, 2387),
        IVec3::new(555, 59, 2515),
    ];
    let blocks = |config| {
        let g = TerrainGenerator::new(config, &r).unwrap();
        cells.map(|cell| name_of(&r, block_at(&g, cell)))
    };
    let mut plants_only = config.clone();
    plants_only.loose = None;
    assert_eq!(blocks(plants_only), ["fallen_branch", "poppy", "reed"]);
    let mut stones_only = config.clone();
    stones_only.habitats = None;
    assert_eq!(blocks(stones_only), ["rock", "rock", "flint"]);

    let roles = config.habitats.as_mut().unwrap();
    roles.fallen_branch = Some(roles.flower.clone());
    roles.reed = roles.flower.clone();
    assert_eq!(blocks(config), ["rock", "poppy", "poppy"]);
}

/// A pack can map grass to air; the role alone must not make that surface support a stone.
#[test]
fn empty_grass_role_cannot_support_loose_stones() {
    let r = registry();
    let mut config = settings(REFERENCE_SEED);
    config.blocks.grass = "air".parse().unwrap();
    config.loose.as_mut().unwrap().rock_chance = 1.;
    let g = TerrainGenerator::new(config, &r).unwrap();
    for stone in stones(&g, &r, [-16..16, -16..16]) {
        assert_ne!(stone.ground, "air", "floating stone at {}", stone.cell);
    }
}

/// Without the `loose` settings no stones are scattered.
#[test]
fn no_loose_config_no_stones() {
    let r = registry();
    let mut config = settings(REFERENCE_SEED);
    config.loose = None;
    let g = TerrainGenerator::new(config, &r).unwrap();
    assert!(stones(&g, &r, AREA).is_empty());
}
