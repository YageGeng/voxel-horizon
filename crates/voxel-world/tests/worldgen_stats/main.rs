//! Deterministic samples of the shipped terrain. Set VOXEL_WORLDGEN_SEED to replay one case.

// Keep the wider, opt-in surface walk separate from the regular chunk sample.
mod search;

use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

use bevy::math::{IVec3, Vec3};
use voxel_assets::ContentRules;
use voxel_block::{BlockId, BlockRegistry, ViewMedium};
use voxel_chunk::{Chunk, ChunkPos};
use voxel_core::WorldSeed;
use voxel_physics::PlayerMotion;
use voxel_world::Generator;
use voxel_worldgen::{Rock, TERRAIN_REVISION};

// Include both signed extremes, the default world and the established spawn regressions.
const SEEDS: [i32; 8] = [
    i32::MIN,
    -1_980_697_397,
    -1,
    0,
    1,
    20_261_128,
    123_456_789,
    i32::MAX,
];

// These still exist for crafting and old content but must never occur naturally.
const LEGACY: [&str; 5] = [
    "veloren_rock",
    "veloren_coal",
    "veloren_iron",
    "coal_ore",
    "iron_ore",
];

/// Load the same installed content for the regular and extended world surveys.
fn shipped_rules() -> ContentRules {
    let root =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/content");
    ContentRules::load_dir(&root).expect("bundled content")
}

/// A resource count and the closest sampled block, including its replay coordinates.
#[derive(Default)]
struct Resource {
    count: u32,
    nearest: Option<(i32, [i32; 3])>,
}

impl Resource {
    /// Use Manhattan distance and break ties by absolute position, independent of visit order.
    fn record(&mut self, spawn: IVec3, cell: IVec3) {
        self.count += 1;
        let candidate = ((cell - spawn).abs().element_sum(), cell.to_array());
        if self.nearest.is_none_or(|old| candidate < old) {
            self.nearest = Some(candidate);
        }
    }
}

impl std::fmt::Display for Resource {
    /// Distinguish an absent resource from one at zero distance.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "count={}", self.count)?;
        if let Some((distance, cell)) = self.nearest {
            write!(f, " nearest={cell:?} distance={distance}")?;
        }
        Ok(())
    }
}

/// A bounded survey uses the real spawn search and the same generator as the server.
struct Survey<'a> {
    terrain: Generator,
    blocks: &'a BlockRegistry,
    spawn: IVec3,
}

impl<'a> Survey<'a> {
    /// Start with a fresh set of terrain caches for each signed seed.
    fn new(rules: &'a ContentRules, seed: i32) -> Self {
        let blocks = &rules.blocks.0;
        let terrain = Generator::from_settings(
            &rules.worldgen,
            blocks,
            Some(WorldSeed(seed)),
        )
        .expect("compile shipped terrain");
        let spawn = terrain.spawn_cell(blocks);
        Self {
            terrain,
            blocks,
            spawn,
        }
    }

    /// Read final generated cells once per slice, including overhangs from other layers.
    fn reader(&self) -> impl FnMut(IVec3) -> BlockId + '_ {
        let mut chunks = BTreeMap::new();
        move |cell| {
            let (pos, local) = ChunkPos::from_world(cell);
            assert!(
                pos.in_world(),
                "seed={} spawn={} outside world at {cell}",
                self.terrain.config().seed,
                self.spawn
            );
            chunks
                .entry(pos)
                .or_insert_with(|| self.terrain.generate(pos))
                .get(local)
        }
    }

    /// Return the first missing support or obstruction using the spawn search's baked boxes.
    fn obstruction(
        &self,
        feet: IVec3,
        read: &mut impl FnMut(IVec3) -> BlockId,
    ) -> Option<IVec3> {
        let body =
            PlayerMotion::body_at(feet.as_vec3() + Vec3::new(0.5, 0., 0.5));
        let below = feet - IVec3::Y;
        let support = read(below);
        let floor = self.blocks.state(support);
        let probe = body.translated(-0.01 * Vec3::Y);
        if self.blocks.block_of(support).view_medium != ViewMedium::Air
            || !floor.solid
            || !floor
                .collision
                .iter()
                .any(|b| probe.intersects(&b.translated(below.as_vec3())))
        {
            return Some(below);
        }
        body.collision_cells().find(|&cell| {
            let id = read(cell);
            self.blocks.block_of(id).view_medium != ViewMedium::Air
                || self
                    .blocks
                    .state(id)
                    .collision
                    .iter()
                    .any(|b| body.intersects(&b.translated(cell.as_vec3())))
        })
    }

    /// Test the final generated collision shapes, including trees and overhanging blocks.
    fn check_spawn(&self) {
        // Use identical footing and clearance criteria for spawn and every step of the walk.
        let spawn = self.spawn;
        let seed = self.terrain.config().seed;
        let mut read = self.reader();
        let obstruction = self
            .obstruction(spawn, &mut read)
            .map(|cell| (cell, self.blocks.state_name(read(cell))));
        assert_eq!(obstruction, None, "seed={seed} spawn={spawn} unsafe");
        for distance in 0..=4 {
            let cell = spawn + IVec3::Y - IVec3::Z * distance;
            assert_eq!(
                read(cell),
                BlockId::AIR,
                "seed={seed} spawn={spawn} blocked view at {cell}"
            );
        }
    }

    /// Sample a 17 by 17 habitat grid at chunk intervals around the exact spawn.
    fn report(&self) -> String {
        let mut biomes = BTreeMap::new();
        for z in -8..=8 {
            for x in -8..=8 {
                let point = self.spawn + IVec3::new(x, 0, z) * Chunk::SIZE;
                let biome = self.terrain.0.biome(point.x, point.z);
                *biomes.entry(biome).or_insert(0_u32) += 1;
            }
        }
        let mut lines = vec![
            format!(
                "seed={} revision={TERRAIN_REVISION} spawn={}",
                self.terrain.config().seed,
                self.spawn
            ),
            format!("biomes {biomes:?}"),
        ];
        self.resources(&mut lines);
        lines.join("\n")
    }

    /// Project the spawn neighborhood onto layer zero for deeper cave samples.
    fn sample_chunks(&self) -> BTreeSet<ChunkPos> {
        let center = ChunkPos::from_world(self.spawn).0;
        let mut positions = BTreeSet::new();
        // Sort by coordinates and avoid double-counting a deep layer near a low spawn.
        for pos in std::iter::once(center)
            .chain(center.neighbors().map(|(_, pos)| pos))
        {
            positions.insert(pos);
            positions.insert(ChunkPos(pos.0.with_y(0)));
        }
        positions
    }

    /// Count logs and every current or retired geological resource, even when absent.
    fn resources(&self, lines: &mut Vec<String>) {
        let config = self.terrain.config();
        let logs = self
            .blocks
            .tag(&"logs".parse().expect("tag name"))
            .expect("log tag");
        let mut timber = Resource::default();
        // Bind by block once so all host states count towards their common mineral.
        let mut minerals = BTreeMap::new();
        for rock in Rock::ALL.map(Rock::key) {
            for name in [
                format!("{rock}_raw"),
                format!("{rock}_gravel"),
                format!("loose_{rock}"),
            ] {
                let kind = self.blocks.block_by_name(&name).expect("rock type");
                minerals.insert(kind, Resource::default());
            }
        }
        for ore in &config.ores {
            for name in std::iter::once(&ore.block).chain(ore.nugget.as_ref()) {
                let kind = self.blocks.block_by_id(name).expect("ore or clue");
                minerals.insert(kind, Resource::default());
            }
        }
        let legacy = LEGACY.map(|name| {
            let kind = self.blocks.block_by_name(name).expect("legacy block");
            minerals.insert(kind, Resource::default());
            kind
        });
        // Number states by first appearance in the sample. Adding an unrelated
        // block to the registry can renumber every runtime ID without changing terrain.
        let mut codes = vec![None; self.blocks.state_count()];
        let mut states = Vec::new();
        let mut encode = |id: BlockId| {
            *codes
                .get_mut(usize::from(id.0))
                .expect("registered state")
                .get_or_insert_with(|| {
                    let code = u16::try_from(states.len())
                        .expect("state index fits BlockId");
                    states.push(id);
                    code.to_le_bytes()
                })
        };
        let mut digest = blake3::Hasher::new();
        let mut bytes = Vec::with_capacity(Chunk::VOLUME * 2 + 2);
        for pos in self.sample_chunks() {
            assert!(pos.in_world(), "seed={} chunk={pos:?}", config.seed);
            let chunk = self.terrain.generate(pos);
            bytes.clear();
            // Preserve storage order and distinguish every occupied cover position.
            chunk.for_each_matching(
                |_| true,
                |local, id| {
                    bytes.extend_from_slice(&encode(id));
                    let cell = pos.origin() + local.as_ivec3();
                    if self.blocks.has_tag(id, logs) {
                        timber.record(self.spawn, cell);
                    } else if let Some(resource) =
                        minerals.get_mut(&self.blocks.state(id).block)
                    {
                        resource.record(self.spawn, cell);
                    }
                },
            );
            if let Some(covers) = chunk.visuals() {
                let entries = covers.entries();
                bytes.extend_from_slice(&(entries.len() as u16).to_le_bytes());
                for (index, id) in entries {
                    bytes.extend_from_slice(&index.to_le_bytes());
                    bytes.extend_from_slice(&encode(id));
                }
            } else {
                bytes.extend_from_slice(&0_u16.to_le_bytes());
            }
            digest.update(&bytes);
        }
        // Bind the codes to full names and properties, formatted once per state.
        for id in states {
            let name = self.blocks.state_name(id);
            digest.update(&(name.len() as u64).to_le_bytes());
            digest.update(name.as_bytes());
        }
        // A baseline refresh must never make a resurrected legacy block acceptable.
        let legacy_total: u32 = legacy
            .iter()
            .map(|k| minerals.get(k).expect("legacy row").count)
            .sum();
        assert_eq!(
            legacy_total, 0,
            "seed={} natural legacy blocks",
            config.seed
        );
        lines.push(format!("logs {timber}"));
        for (kind, resource) in minerals {
            lines.push(format!("{} {resource}", self.blocks.block(kind).name));
        }
        lines.push(format!("cells {}", digest.finalize()));
    }
}

/// Keep single-seed replay scoped to the requested world even in the row check.
fn selected_seed() -> Option<i32> {
    std::env::var("VOXEL_WORLDGEN_SEED").ok().map(|raw| {
        let seed = raw.parse::<i32>().expect("signed VOXEL_WORLDGEN_SEED");
        assert!(
            SEEDS.contains(&seed),
            "choose a recorded seed from {SEEDS:?}"
        );
        seed
    })
}

/// Catch missing zero rows, duplicate host variants and accidental legacy generation.
#[test]
fn geology_resource_rows() {
    let rules = shipped_rules();
    let survey = Survey::new(&rules, selected_seed().unwrap_or(20_261_128));
    let mut lines = Vec::new();
    survey.resources(&mut lines);
    let mut rows = BTreeMap::new();
    for line in &lines {
        if let Some(row) = line.strip_prefix("horizon:") {
            let (name, rest) =
                row.split_once(" count=").expect("counted block");
            let count = rest
                .split_whitespace()
                .next()
                .unwrap()
                .parse::<u32>()
                .unwrap();
            assert_eq!(rest.contains(" nearest="), count > 0, "{line}");
            assert!(rows.insert(name, count).is_none(), "duplicate {name}");
        }
    }
    let counts = [
        rows.keys().filter(|s| s.ends_with("_raw")).count(),
        rows.keys().filter(|s| s.ends_with("_gravel")).count(),
        rows.keys().filter(|s| s.starts_with("ore_")).count(),
        rows.keys().filter(|s| s.ends_with("_nugget")).count(),
        rows.keys().filter(|s| s.starts_with("loose_")).count(),
    ];
    assert_eq!(counts, [9, 9, 22, 10, 9]);
    let legacy_total: u32 = LEGACY.iter().map(|name| rows[name]).sum();
    assert_eq!(legacy_total, 0);
    assert_eq!(rows.len(), counts.iter().sum::<usize>() + LEGACY.len());
}

/// Print changed samples with a replay command instead of hiding drift in a workspace-wide total.
#[test]
fn spawn_and_distributions_match_the_recorded_worlds() {
    // Share the installed rules and seed filter across the two baseline checks.
    let selected = selected_seed();
    let rules = shipped_rules();
    // Keep pack identity in the replay log so unrelated recipe changes do not rewrite terrain baselines.
    let rules_hash =
        blake3::Hash::from_bytes(rules.gameplay.for_world(&rules.worldgen));
    println!("gameplay rules {rules_hash}");
    // Preserve the same sample boundaries on checkouts with platform line endings.
    let baseline = include_str!("baseline.txt").replace("\r\n", "\n");
    let baseline: Vec<_> = baseline.trim().split("\n\n").collect();
    let mut changed = Vec::new();
    for (index, seed) in SEEDS.into_iter().enumerate() {
        if selected.is_some_and(|only| only != seed) {
            continue;
        }
        println!(
            "VOXEL_WORLDGEN_SEED={seed} cargo test -p voxel-world --test worldgen_stats -- --nocapture"
        );
        let sample = Survey::new(&rules, seed);
        sample.check_spawn();
        let observed = sample.report();
        let expected = baseline.get(index).copied().unwrap_or_default();
        if observed != expected {
            println!("--- baseline\n{expected}\n+++ generated\n{observed}");
            changed.push(seed);
        } else {
            println!("{observed}");
        }
    }
    assert!(
        changed.is_empty(),
        "review changed terrain for seeds {changed:?}"
    );
    assert_eq!(baseline.len(), SEEDS.len(), "unexpected baseline samples");
}
