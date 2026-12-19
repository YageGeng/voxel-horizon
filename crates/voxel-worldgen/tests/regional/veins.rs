//! Public generation must replay the same mineral across signed tile and region seams.
use super::pack;
use glam::IVec3;
use std::collections::BTreeMap;
use voxel_block::{BlockId, BlockRegistry};
use voxel_chunk::{Chunk, ChunkPos, LocalPos};
use voxel_worldgen::{Rock, TerrainGenerator, WorldgenConfig};

/// A flat seafloor puts the center of a lapis cluster on the limestone/marble contact at Y=32.
struct Seam<'a> {
    config: WorldgenConfig,
    blocks: &'a BlockRegistry,
    edge: i32,
}

impl<'a> Seam<'a> {
    /// The lowest slice seam inside the world, where the two host rocks meet.
    const CONTACT: i32 = Chunk::SIZE;

    /// Make every origin draw one cluster while retaining underwater plants in the upper slice.
    fn new(
        mut config: WorldgenConfig,
        blocks: &'a BlockRegistry,
        edge: i32,
        seed: i32,
    ) -> Self {
        config.seed = seed;
        // Eight blocks of water admit both algae and the warm or temperate seaweeds.
        config.sea_level = Some(144);
        config.height_spline = vec![[0., -8.]];
        config.mountain_frequency = 0.;
        config.detail_frequency = 0.;
        config.tree_chance = 0.;
        config.ruins = None;
        config.cave_threshold = 0.;
        let geology = config.geology.as_mut().expect("shipped geology");
        geology.basin = [[Rock::Limestone, Rock::Marble, Rock::Granite]; 3];
        // The seafloor at 136 keeps limestone down to the contact.
        geology.top_thickness = [137 - Self::CONTACT; 2];
        config.ores.retain(|o| o.salt == 1320);
        let window = config
            .ores
            .first_mut()
            .and_then(|ore| ore.windows.first_mut())
            .expect("lapis window");
        window.rarity = 1;
        window.density = 1.;
        window.size = 6;
        window.half_height = Some(6);
        // A window of exactly two half-heights pins the center at the contact.
        window.min_depth = 136 - Self::CONTACT - 6;
        window.max_depth = 136 - Self::CONTACT + 6;
        Self {
            config,
            blocks,
            edge,
        }
    }

    /// Prove that a single origin owns the central cube before testing any replay order.
    #[expect(
        clippy::indexing_slicing,
        reason = "The four quadrants and two heights have fixed, exhaustively checked indices."
    )]
    fn witness(&self, first: &TerrainGenerator) -> BTreeMap<ChunkPos, Chunk> {
        let edge = self.edge;
        // Only these four cells could reach [edge-2,edge+1] with radius six.
        // Use the public coordinate hash independently of the replay enumerator.
        let q = edge.div_euclid(16);
        let mut centers = Vec::new();
        for z in q - 1..=q {
            for x in q - 1..=q {
                let offset = |k: u64| {
                    (first.animal_sample([x, z], (1320 << 32) | k) % 16) as i32
                };
                let (cx, cz) = (16 * x + offset(1), 16 * z + offset(2));
                if [cx, cz].iter().all(|v| (edge - 8..=edge + 7).contains(v)) {
                    centers.push((x, z, cx, cz));
                }
            }
        }
        assert_eq!(centers, [(q - 1, q - 1, edge - 1, edge - 1)]);
        let tile = edge.div_euclid(32);
        let mut reference = BTreeMap::new();
        for x in [tile - 1, tile] {
            for z in [tile - 1, tile] {
                for y in [0, 1, 4] {
                    let pos = ChunkPos(IVec3::new(x, y, z));
                    reference.insert(pos, first.generate(pos));
                }
            }
        }
        // Even the farthest corner lies inside the central sphere without any extra lobes.
        let mut hits = [[0; 2]; 4];
        for z in edge - 2..=edge + 1 {
            for x in edge - 2..=edge + 1 {
                for y in Self::CONTACT - 2..Self::CONTACT + 2 {
                    let (pos, local) =
                        ChunkPos::from_world(IVec3::new(x, y, z));
                    let state =
                        reference.get(&pos).expect("central chunk").get(local);
                    if self.blocks.block_of(state).name.path()
                        == "ore_lapis_lazuli"
                    {
                        let host = if y < Self::CONTACT {
                            "marble"
                        } else {
                            "limestone"
                        };
                        assert_eq!(
                            self.blocks.property(state, "host"),
                            Some(host)
                        );
                        let quadrant =
                            usize::from(x >= edge) + 2 * usize::from(z >= edge);
                        hits[quadrant][usize::from(y >= Self::CONTACT)] += 1;
                    }
                }
            }
        }
        // Each row crosses X, each column crosses Z, and both diagonals cross the corner.
        assert_eq!(hits, [[8, 8]; 4], "edge {edge}, origin {centers:?}");
        let overlays: usize = reference
            .values()
            .filter_map(Chunk::visuals)
            .map(|v| v.entries().len())
            .sum();
        assert!(
            overlays > 0,
            "edge={edge} habitat={:?}",
            first.habitat_at(edge, edge)
        );
        println!(
            "edge {edge}, seed {}, origin {centers:?}, hits {hits:?}, overlays {overlays}",
            self.config.seed
        );

        reference
    }

    /// Rebuild the same ordered snapshots cold, concurrently, and through a cache reload.
    fn check(&self, evict: bool) {
        let fresh = || {
            TerrainGenerator::new(self.config.clone(), self.blocks)
                .expect("seam configuration")
        };
        let first = fresh();
        let reference = self.witness(&first);
        let positions: Vec<_> = reference.keys().copied().collect();
        let reverse = fresh();
        let stitched: BTreeMap<_, _> = positions
            .iter()
            .rev()
            .map(|&pos| (pos, reverse.generate(pos)))
            .collect();
        assert_eq!(stitched, reference);
        // Mix the three heights and four tiles, including concurrent misses on the same key.
        let parallel = fresh();
        let shuffled: BTreeMap<_, _> = std::thread::scope(|scope| {
            let workers = [8, 1, 10, 2, 9, 0, 6, 4, 7, 11, 3, 5].map(|i| {
                let pos = *positions.get(i).expect("one of twelve chunks");
                let g = &parallel;
                scope.spawn(move || (pos, g.generate(pos)))
            });
            workers
                .into_iter()
                .map(|w| w.join().expect("tile worker"))
                .collect()
        });
        assert_eq!(shuffled, reference);
        if evict {
            // Publish 1024 other tiles in 103 different regions. No old Arc is retained.
            for i in 0..1024 {
                let pos = ChunkPos(IVec3::new(16 * (100 + i / 10), 0, i % 10));
                first.biome_tile(pos).expect("playable tile");
            }
            assert!(
                positions
                    .iter()
                    .all(|p| first.resident_tile((p.0.x, p.0.z)).is_none())
            );
            assert_eq!(first.erosion_cache_stats().entries, 96);
        }
        let before = first.erosion_cache_stats().builds;
        let reloaded: BTreeMap<_, _> = positions
            .into_iter()
            .map(|pos| (pos, first.generate(pos)))
            .collect();
        assert_eq!(reloaded, reference);
        if evict {
            assert_eq!(first.erosion_cache_stats().builds, before + 4);
        }
        // Compare complete state names, including host properties and sparse water decorations.
        let names: Vec<_> = (0..self.blocks.state_count())
            .map(|i| self.blocks.state_name(BlockId(i as u16)))
            .collect();
        let name = |id: BlockId| {
            names
                .get(usize::from(id.0))
                .expect("registered state")
                .as_str()
        };
        for (pos, expected) in &reference {
            for replay in [&stitched, &shuffled, &reloaded] {
                let actual = replay.get(pos).expect("replayed position");
                for i in 0..Chunk::VOLUME {
                    let p = LocalPos::from_index(i).expect("in-chunk slot");
                    assert_eq!(name(actual.get(p)), name(expected.get(p)));
                }
                let visuals = |c: &Chunk| {
                    c.visuals()
                        .into_iter()
                        .flat_map(|v| v.entries())
                        .map(|(i, id)| (i, name(id)))
                        .collect::<Vec<_>>()
                };
                assert_eq!(visuals(actual), visuals(expected));
            }
        }
    }
}

/// Signed origin cells must agree on both sides of every tile, region and Y seam.
#[test]
fn signed_seams_replay_real_veins() {
    let (rules, config) = pack();
    for (edge, seed) in [
        (-512, 20261377),
        (-32, 20262420),
        (0, 20261163),
        (32, 20261551),
        (512, 20261152),
    ] {
        Seam::new(config.clone(), &rules.blocks.0, edge, seed).check(false);
    }
}

/// Rebuild the negative region corner only after both normal cache limits have been exceeded.
#[test]
#[ignore = "evict 1024 tiles and 96 regions before replaying a known ore body"]
fn signed_seams_after_eviction() {
    let (rules, config) = pack();
    Seam::new(config, &rules.blocks.0, -512, 20261377).check(true);
}

/// Exercise every registered host through real slices, including the other windows' forbidden hosts.
#[test]
fn veins_replace_only_the_selected_windows_natural_hosts() {
    let (rules, mut config) = pack();
    let blocks = &rules.blocks.0;
    config.height_spline = vec![[0., 160.]];
    config.continent_frequency = 0.;
    config.mountain_frequency = 0.;
    config.detail_frequency = 0.;
    config.tree_chance = 0.;
    config.ruins = None;
    config.cave_threshold = 0.;
    // The flat plain lies 160 blocks above sea level.
    let ground = config.sea_level.unwrap() + 160;
    let mut catalog = std::mem::take(&mut config.ores);
    for ore in &mut catalog {
        let count = ore.windows.len() as u32;
        for w in &mut ore.windows {
            w.rarity = count;
            w.density = 1.;
        }
    }
    let mut combinations = 0;
    for rock in Rock::ALL {
        config.geology.as_mut().unwrap().basin = [[rock; 3]; 3];
        config.ores.clear();
        let bare = TerrainGenerator::new(config.clone(), blocks).unwrap();
        assert_eq!(bare.surface_height(0, 0), ground);
        let base: Vec<_> = (1..=9)
            .map(|layer| {
                let pos = ChunkPos(IVec3::Y * layer);
                (pos, bare.generate(pos))
            })
            .collect();
        let raw = blocks
            .state_by_name(&format!("{}_raw", rock.key()))
            .unwrap();
        for ore in &catalog {
            config.ores = vec![ore.clone()];
            let g = TerrainGenerator::new(config.clone(), blocks).unwrap();
            let mut hits = 0;
            for (pos, original) in &base {
                let chunk = g.generate(*pos);
                for (local, old, new) in chunk.changes_from(original) {
                    let depth = ground - pos.origin().y - local.as_ivec3().y;
                    // A later surface clue can occupy the cell above the ground.
                    if depth < 0 {
                        continue;
                    }
                    assert_eq!(old, raw);
                    assert_eq!(blocks.block_of(new).name, ore.block);
                    assert_eq!(blocks.property(new, "host"), Some(rock.key()));
                    assert!(
                        ore.windows.iter().any(|w| w.hosts.contains(&rock)
                            && (w.min_depth..=w.max_depth).contains(&depth)),
                        "{} at depth {depth} in {rock:?}",
                        ore.block
                    );
                    hits += 1;
                }
            }
            let allowed = ore.windows.iter().any(|w| w.hosts.contains(&rock));
            assert_eq!(hits > 0, allowed, "{} in {rock:?}", ore.block);
            combinations += usize::from(hits > 0);
        }
    }
    assert_eq!(combinations, 51);
}

/// Changing array order or removing an ineligible mineral must not shift another mineral's draws.
#[test]
fn veins_ignore_catalog_order_and_unrelated_minerals() {
    let (rules, mut config) = pack();
    config.height_spline = vec![[0., -3.]];
    config.mountain_frequency = 0.;
    config.detail_frequency = 0.;
    config.tree_chance = 0.;
    config.ruins = None;
    config.geology.as_mut().unwrap().basin = [[Rock::Granite; 3]; 3];
    config
        .ores
        .retain(|o| matches!(o.salt, 1304 | 1305 | 1312 | 1321));
    for ore in &mut config.ores {
        for w in &mut ore.windows {
            w.rarity = 2;
        }
    }
    let generate = |config: &WorldgenConfig| {
        let terrain =
            TerrainGenerator::new(config.clone(), &rules.blocks.0).unwrap();
        (-4..=4)
            .map(|layer| terrain.generate(ChunkPos(IVec3::new(-1, layer, -1))))
            .collect::<Vec<_>>()
    };
    let expected = generate(&config);
    let mut minerals = std::collections::BTreeSet::new();
    for chunk in &expected {
        chunk.for_each_matching(
            |state| rules.blocks.0.property(state, "host").is_some(),
            |_, id| {
                minerals.insert(rules.blocks.0.block_of(id).name.path());
            },
        );
    }
    assert!(
        minerals.contains("ore_bismuthinite")
            && minerals.contains("ore_sphalerite"),
        "{minerals:?}"
    );
    assert!(!minerals.contains("ore_bituminous_coal"));
    config.ores.reverse();
    for ore in &mut config.ores {
        ore.windows.reverse();
    }
    assert_eq!(generate(&config), expected);
    config.ores.retain(|o| o.salt != 1312);
    assert_eq!(generate(&config), expected);
}
