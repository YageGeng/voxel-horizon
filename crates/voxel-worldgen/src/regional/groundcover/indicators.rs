//! Surface evidence of winning ore cells and of the rock immediately below the cover.

use crate::{
    IndicatorConfig,
    regional::{
        column::Column,
        field::hash,
        palette::IndicatorSupport,
        ruins::Write,
        veins::{Replay, Vein, VeinIndex},
    },
};
use glam::I64Vec2;
use typed_builder::TypedBuilder;
use voxel_block::BlockId;
use voxel_chunk::{BiomeTile, Chunk, ChunkPos};

const SIDE: i64 = Chunk::SIZE as i64;
const _: () = assert!(BiomeTile::CELLS == 16 * u64::BITS as usize);

/// Borrow the tile's original terrain and mine survey only while choosing destinations.
#[derive(TypedBuilder)]
pub(in crate::regional) struct Indicators<'a, 'g> {
    replay: &'a mut Replay<'g>,
    origin: I64Vec2,
    columns: &'a [Column],
    veins: &'a VeinIndex,
    footprint: &'a [u64; 16],
}

impl IndicatorConfig {
    /// Keep half of all rolls at home. The remaining bits select an integer
    /// point in row-major order, independently of platform pointer width.
    fn displacement(&self, bits: u64) -> I64Vec2 {
        let radius = i64::from(self.offset);
        if radius == 0 || bits & 1 == 0 {
            return I64Vec2::ZERO;
        }
        let mut offsets = (-radius..=radius)
            .flat_map(|z| (-radius..=radius).map(move |x| I64Vec2::new(x, z)))
            .filter(|p| (1..=radius * radius).contains(&p.length_squared()));
        let count = offsets.clone().count() as u64;
        offsets
            .nth(((bits >> 1) % count) as usize)
            .expect("positive radius has nonzero offsets")
    }
}

impl Indicators<'_, '_> {
    /// Clip in wide coordinates before indexing. A playable tile never extends beyond i32.
    fn index(&self, p: I64Vec2) -> Option<usize> {
        let local = p - self.origin;
        (local.min_element() >= 0 && local.max_element() < SIDE)
            .then(|| (local.x + SIDE * local.y).cast_unsigned() as usize)
    }

    /// Elect the highest actual winner in each sampled source column, then
    /// apply a single budget across the entire body before clipping destinations.
    fn ranked(&mut self, vein: &Vein) -> Vec<(u64, I64Vec2, i32)> {
        let config = self.replay.config;
        let rules = &config
            .geology
            .as_ref()
            .expect("ore requires geology")
            .indicators;
        let (lo, hi) = vein.bounds();
        let lo = lo.max(I64Vec2::splat(i64::from(i32::MIN)));
        let hi = hi.min(I64Vec2::splat(i64::from(i32::MAX)));
        let sample = vein.channel(14);
        let rank = vein.channel(15);
        let mut ranked = Vec::new();
        let mut outside = None;
        for z in lo.y..=hi.y {
            for x in lo.x..=hi.x {
                let p = I64Vec2::new(x, z);
                if !hash(config.seed, p, sample)
                    .is_multiple_of(u64::from(rules.one_in))
                {
                    continue;
                }
                // Never wrap an outside source into the local biome or vein index.
                let index = self.index(p);
                let probe;
                let column = if let Some(i) = index {
                    self.columns.get(i).expect("local column")
                } else {
                    probe = self.replay.column(p);
                    &probe
                };
                let layers =
                    column.layers.as_ref().expect("ore requires layers");
                // The geometric span already intersects the absolute window and world.
                let Some(span) = vein.span(p, layers.smooth) else {
                    continue;
                };
                let ground = column.surface.terrain.ground;
                let bottom = (*span.start()).max(ground - rules.depth);
                let top = (*span.end()).min(column.raw_top).min(ground);
                if !vein.can_replace(layers, bottom..=top) {
                    continue;
                }
                let winner = (bottom..=top).rev().find(|&y| {
                    let result = match index {
                        Some(i) => column.winner(p, y, self.veins.at(i)),
                        None => {
                            // A single lazy replay covers all sampled outside sources.
                            // Include nonmetals and bodies that cannot touch the tile.
                            let contenders = outside.get_or_insert_with(|| {
                                self.replay.intersecting(lo, hi, false)
                            });
                            column.winner(p, y, contenders.iter())
                        },
                    };
                    result.is_some_and(|(key, _)| key == vein.key)
                });
                if let Some(y) = winner {
                    ranked.push((hash(config.seed, p, rank), p, y));
                }
            }
        }
        ranked.sort_unstable_by_key(|&(ticket, p, _)| (ticket, p.y, p.x));
        ranked.truncate(rules.cap as usize);
        ranked
    }

    /// Validate the shared destination after resolving conflicting votes.
    /// Gravel, terracotta, snow and ice allow loose rocks even when a metal roll fails.
    #[expect(
        clippy::indexing_slicing,
        reason = "Every local index addresses a footprint bit and every substrate is a bound state."
    )]
    fn landing(&self, i: usize, nugget: BlockId) -> Option<Write> {
        let column = &self.columns[i];
        let surface = column.surface;
        if surface.terrain.water.is_some()
            || self.footprint[i / 64] & (1 << (i % 64)) != 0
        {
            return None;
        }
        let config = self.replay.config;
        let ids = self.replay.ids;
        let p = self.origin + I64Vec2::new(i as i64 % SIDE, i as i64 / SIDE);
        let bare = column.feature == BlockId::AIR;
        // Skip empty rolls before resolving support, but keep a possible pebble
        // when the actual top is terracotta and cannot take a nugget.
        let can_place_nugget =
            nugget != BlockId::AIR && (bare || ids.dry_plant(column.feature));
        let rates = &config.geology.as_ref()?.indicators;
        let loose = bare
            && hash(config.seed, p, 806)
                .is_multiple_of(u64::from(rates.loose_one_in));
        if !loose && !can_place_nugget {
            return None;
        }
        // The same red terrain can end in terracotta or bare rock. Resolve
        // the supporting state even when its slice has never been generated.
        let ground = surface.terrain.ground;
        let base = surface.substrate(
            ground,
            ids,
            config.dirt_depth,
            column.layers.as_ref(),
        );
        let state = match ids.indicator_support[usize::from(base.0)] {
            IndicatorSupport::Both if can_place_nugget => nugget,
            IndicatorSupport::Both | IndicatorSupport::LooseOnly if loose => {
                // A buried cave or ore cannot change the rock represented by the pebble.
                let raw = column.raw_top.max(ChunkPos::MIN_Y * Chunk::SIZE);
                ids[column.layers.as_ref()?.rock_at(raw)].loose
            },
            _ => return None,
        };
        // A winning vein replaces even a valid raw support with exposed ore.
        column
            .winner(p, ground, self.veins.at(i))
            .is_none()
            .then_some(Write {
                y: ground + 1,
                column: i as u16,
                state,
            })
    }

    /// Merge metal votes in winning order, then sample loose rocks independently.
    /// Only the resulting sparse, height-sorted writes survive tile construction.
    #[expect(
        clippy::indexing_slicing,
        reason = "The local index is clipped to the tile before reading or recording a vote."
    )]
    pub(in crate::regional) fn collect(mut self) -> Box<[Write]> {
        let config = self.replay.config;
        let Some(geology) = &config.geology else {
            return Box::default();
        };
        let rules = &geology.indicators;
        let pad = I64Vec2::splat(i64::from(rules.offset));
        let upper = self.origin + I64Vec2::splat(SIDE - 1);
        let mut nuggets = [BlockId::AIR; BiomeTile::CELLS];
        // Both iterators are ordered, so the first valid vote wins a shared destination.
        for vein in
            self.replay
                .intersecting(self.origin - pad, upper + pad, true)
        {
            let channel = vein.channel(16);
            for (_, p, y) in self.ranked(&vein) {
                let target =
                    p + rules.displacement(hash(config.seed, p, channel));
                let Some(i) = self.index(target) else {
                    continue;
                };
                let ground = self.columns[i].surface.terrain.ground;
                if nuggets[i] == BlockId::AIR
                    && (0..=rules.depth).contains(&(ground - y))
                {
                    nuggets[i] = vein.deposit.nugget.expect("metal vein");
                }
            }
        }

        let mut writes: Vec<_> = (0..self.columns.len())
            .filter_map(|i| self.landing(i, nuggets[i]))
            .collect();
        writes.sort_unstable_by_key(|w| (w.y, w.column));
        writes.into_boxed_slice()
    }
}

#[cfg(test)]
mod tests {
    use super::Indicators;
    use crate::{
        Biome, Rock, WaterBody, WindowKey, WorldgenConfig,
        regional::{
            column::{Column, Tile},
            ecology::Cave,
            erosion::Region,
            field::hash,
            geology::Layers,
            palette::{IndicatorSupport, Palette},
            profile::{BiomeProfile, Cover},
            veins::{Replay, VeinIndex},
        },
    };
    use glam::{I64Vec2, IVec3};
    use std::{
        collections::{BTreeMap, BTreeSet},
        path::Path,
    };
    use voxel_assets::ContentRules;
    use voxel_block::BlockId;
    use voxel_chunk::{ChunkPos, LocalPos};

    /// Keep real relief available for support tests while removing unrelated obstacles.
    fn limestone() -> (ContentRules, WorldgenConfig) {
        let rules = ContentRules::load_dir(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/content"),
        )
        .unwrap();
        let mut config: WorldgenConfig =
            serde_json::from_str(&rules.worldgen.0).unwrap();
        config.cave_threshold = 0.;
        config.tree_chance = 0.;
        config.blocks.flora = None;
        config.ruins = None;
        let geology = config.geology.as_mut().unwrap();
        geology.basin = [[Rock::Limestone; 3]; 3];
        geology.craton = [[Rock::Limestone; 3]; 2];
        geology.indicators.one_in = 1;
        (rules, config)
    }

    /// Put the ground on a slice boundary and isolate one metal from its lapis competitors.
    fn corner() -> (ContentRules, WorldgenConfig) {
        // Flatten only this fixture so the canyon regression keeps its natural top blocks.
        let (rules, mut config) = limestone();
        config.seed = 61_272;
        // Hold the flat ground at Y=159, directly below the 160 slice boundary.
        config.height_spline =
            vec![[0., (159 - config.sea_level.unwrap()) as f32]];
        config.continent_frequency = 0.;
        config.mountain_frequency = 0.;
        config.detail_frequency = 0.;
        config.biome_frequency = 0.;
        config.geology.as_mut().unwrap().indicators.loose_one_in = u32::MAX;
        config.ores.retain(|o| matches!(o.salt, 1302 | 1320));
        for ore in &mut config.ores {
            let w = &mut ore.windows[0];
            let metal = ore.salt == 1302;
            w.rarity = if metal { 64 } else { 5 };
            w.density = 1.;
            w.size = if metal { 10 } else { 7 };
            w.half_height = Some(if metal { 4 } else { 6 });
            w.min_depth = 14;
            w.max_depth = 18;
        }
        (rules, config)
    }

    /// Materialize the same unmodified inputs as a real tile so a test can change a single column.
    #[derive(typed_builder::TypedBuilder)]
    struct Fixture<'g> {
        replay: Replay<'g>,
        origin: I64Vec2,
        columns: Vec<Column>,
        veins: VeinIndex,
    }

    impl<'g> From<(Replay<'g>, I64Vec2)> for Fixture<'g> {
        /// Use independent land-site queries throughout to cross-check the tile cache.
        fn from((mut replay, origin): (Replay<'g>, I64Vec2)) -> Self {
            let columns = (0..1024)
                .map(|i| replay.column(origin + I64Vec2::new(i % 32, i / 32)))
                .collect();
            let veins = VeinIndex::new(
                origin,
                replay.intersecting(origin, origin + I64Vec2::splat(31), false),
            );
            Self::builder()
                .origin(origin)
                .replay(replay)
                .columns(columns)
                .veins(veins)
                .build()
        }
    }

    impl<'g> Fixture<'g> {
        /// Reuse the production survey while varying only the natural source or destination.
        fn indicators(&mut self) -> Indicators<'_, 'g> {
            Indicators::builder()
                .origin(self.origin)
                .replay(&mut self.replay)
                .columns(&self.columns)
                .veins(&self.veins)
                .footprint(&[0; 16])
                .build()
        }
    }

    /// A one-cell cluster at (-2, 143, 6) projects to (0, 160, 7) across X and Y boundaries.
    /// It sits exactly at the shipped clue depth below the flat Y=159 ground.
    fn isolated() -> (ContentRules, WorldgenConfig) {
        let (rules, mut config) = corner();
        config.seed = 72_881;
        config.ores.retain(|ore| ore.salt == 1302);
        let depth = config.geology.as_ref().unwrap().indicators.depth;
        let window = &mut config.ores[0].windows[0];
        window.size = 1;
        window.half_height = Some(1);
        window.min_depth = depth;
        window.max_depth = depth;
        (rules, config)
    }

    /// Losing columns west of the seam must not consume the eastern tile's shared budget.
    #[test]
    fn whole_vein_cap_requires_winning_columns() {
        let (rules, config) = corner();
        let blocks = rules.blocks.0.as_ref();
        let ids = Palette::try_from((&config, blocks)).unwrap();
        let nugget = blocks.state_by_name("ground_malachite_nugget").unwrap();
        // Independent five-layer cluster scan. Lapis at (-9,-6) removes three
        // early rolls, but its box never intersects either of the eastern tiles.
        // Each row stores source X/Z, highest winning Y and destination X/Z.
        let expected = [
            ((-1, 4), 144, (1, 3)),
            ((3, 0), 144, (5, -1)),
            ((-2, -6), 143, (-2, -6)),
            ((1, 2), 145, (-1, 1)),
            ((-6, 5), 144, (-6, 5)),
            ((-1, -4), 144, (-1, -7)),
            ((-1, -5), 144, (-1, -5)),
            ((1, 5), 143, (1, 5)),
            ((-5, -1), 145, (-5, -1)),
            ((4, 0), 144, (4, 0)),
            ((-11, -1), 144, (-10, -3)),
            ((-9, -1), 145, (-9, -1)),
        ];
        let source_key = (1302, 0, -1, WindowKey::Normal);
        let mut dry = BTreeSet::new();
        let mut placed = BTreeSet::new();
        let mut lower = BTreeMap::new();
        let mut nonmetal_hints = 0;
        for (x, z) in [(-32, -32), (0, -32), (-32, 0), (0, 0)] {
            let origin = I64Vec2::new(x.into(), z.into());
            let region = Region::build(&config, Region::key(x, z));
            let tile = Tile::build(&config, &region, &ids, origin);
            assert_eq!(tile.at(x, z).terrain.ground, 159);
            let upper = tile.slice(160, &ids, config.dirt_depth);
            upper.for_each_matching(
                |id| id != BlockId::AIR,
                |local, id| {
                    nonmetal_hints += usize::from(id != nugget);
                    let p = local.as_ivec3();
                    assert_eq!(p.y, 0);
                    assert!(dry.insert((x + p.x, z + p.z)));
                },
            );
            // A single lake cell blocks rank 12 but leaves the ore window intact.
            let mut fixture =
                Fixture::from((Replay::from((&config, &region, &ids)), origin));
            if x == -32 && z == -32 {
                fixture.columns[31 * 32 + 23].surface.terrain.water =
                    Some((WaterBody::Lake, 160));
            }
            let metal = fixture.replay.intersecting(
                origin,
                origin + I64Vec2::splat(31),
                true,
            );
            assert_eq!(metal.len(), 1);
            assert_eq!(metal[0].key, source_key);
            let mut indicators = fixture.indicators();
            let ranked = indicators.ranked(&metal[0]);
            assert_eq!(ranked.len(), 12);
            for (&(rank, p, y), &((sx, sz), y_star, _)) in
                ranked.iter().zip(&expected)
            {
                assert_eq!((p, y), (I64Vec2::new(sx, sz), y_star));
                assert_eq!(
                    rank,
                    hash(
                        config.seed,
                        p,
                        hash(
                            config.seed,
                            I64Vec2::new(-1, 0),
                            (1302 << 32) | 15
                        )
                    )
                );
            }
            // Reflected columns tie on the actual hash and must sort by signed Z.
            assert_eq!(ranked[6].0, ranked[7].0);
            for w in indicators.collect() {
                assert_eq!((w.y, w.state), (160, nugget));
                let i = i32::from(w.column);
                assert!(placed.insert((x + i % 32, z + i / 32)));
            }
            let pos = ChunkPos::from_world(IVec3::new(x, 159, z)).0;
            lower.insert(pos, tile.slice(128, &ids, config.dirt_depth));
        }
        assert_eq!(dry, expected.map(|row| row.2).into_iter().collect());
        assert!(placed.len() <= 12 && !placed.is_empty());
        assert_eq!(placed.len(), 11);
        assert!(dry.remove(&(-9, -1)));
        assert_eq!(placed, dry);
        // Rank 13 at (0,3) is a valid, unblocked source and destination.
        assert!(!placed.contains(&(0, 3)));
        let region = Region::build(&config, (0, 0));
        let mut expanded = config.clone();
        expanded.geology.as_mut().unwrap().indicators.cap = 13;
        let extra = Tile::build(&expanded, &region, &ids, I64Vec2::ZERO);
        assert_eq!(
            extra
                .slice(160, &ids, expanded.dirt_depth)
                .get(LocalPos::from_index(3 * 32).unwrap()),
            nugget
        );
        let mut replay = Replay::from((&config, &region, &ids));
        let all = replay.intersecting(
            I64Vec2::new(-13, -10),
            I64Vec2::new(7, 10),
            false,
        );
        let mut winning_columns = 0;
        for z in -10..=10 {
            for x in -13..=7 {
                let p = I64Vec2::new(x, z);
                let col = replay.column(p);
                let count = (141..=145)
                    .filter(|&y| {
                        col.winner(p, y, &all)
                            .is_some_and(|(key, _)| key == source_key)
                    })
                    .count();
                winning_columns += usize::from(count > 0);
                if p == I64Vec2::new(-5, -1) {
                    assert_eq!(count, 5);
                }
                if p == I64Vec2::new(-6, -4) {
                    assert_eq!(count, 0);
                    assert_eq!(col.winner(p, 144, &all).unwrap().0.0, 1320);
                }
            }
        }
        assert_eq!(winning_columns, 142);
        let ore = blocks
            .state_by_name("ore_malachite[host=limestone]")
            .unwrap();
        let mut false_positives = 0;
        let mut max_squared_offset = 0;
        for &(target_x, target_z) in &placed {
            let &((x, z), y_star, _) = expected
                .iter()
                .find(|row| row.2 == (target_x, target_z))
                .unwrap();
            let p = I64Vec2::new(x, z);
            let target = I64Vec2::new(target_x.into(), target_z.into());
            max_squared_offset =
                max_squared_offset.max((p - target).length_squared());
            let source = replay.column(p);
            let source_ground = source.surface.terrain.ground;
            let target_ground = replay.column(target).surface.terrain.ground;
            let depth = config.geology.as_ref().unwrap().indicators.depth;
            assert!((0..=depth).contains(&(source_ground - y_star)));
            assert!((0..=depth).contains(&(target_ground - y_star)));
            let (pos, local) =
                ChunkPos::from_world(IVec3::new(x as i32, y_star, z as i32));
            let generated_ore = lower[&pos].get(local);
            false_positives += usize::from(generated_ore != ore);
            let winner = source.winner(p, y_star, &all);
            assert_eq!(winner, Some((source_key, generated_ore)));
        }
        assert_eq!(
            (false_positives, nonmetal_hints, max_squared_offset),
            (0, 0, 9)
        );
        println!(
            "winning_columns={winning_columns}, placed={}, false_positives={false_positives}, nonmetal={nonmetal_hints}, max_squared_offset={max_squared_offset}",
            placed.len()
        );
    }

    /// A tile with no local ore receives an external winner only within both depth limits.
    #[test]
    fn outside_winner_obeys_both_cliff_depths() {
        let (rules, mut config) = isolated();
        let blocks = rules.blocks.0.as_ref();
        let ids = Palette::try_from((&config, blocks)).unwrap();
        let region = Region::build(&config, (0, 0));
        let origin = I64Vec2::ZERO;
        let nugget = ids.ores[0].nugget.unwrap();
        let target = 7 * 32;
        let tile = Tile::build(&config, &region, &ids, origin);
        // Ask for the clue first, without materializing a supporting slice or neighboring tile.
        let upper = tile.slice(160, &ids, config.dirt_depth);
        assert_eq!(upper.get(LocalPos::from_index(target).unwrap()), nugget);
        let west = Region::build(&config, (-1, 0));
        let source_tile =
            Tile::build(&config, &west, &ids, I64Vec2::new(-32, 0));
        let lower = source_tile.slice(128, &ids, config.dirt_depth);
        let (_, source) = ChunkPos::from_world(IVec3::new(-2, 143, 6));
        assert_eq!(
            blocks.block_of(lower.get(source)).name.path(),
            "ore_malachite"
        );
        let mut fixture =
            Fixture::from((Replay::from((&config, &region, &ids)), origin));
        assert_eq!(fixture.veins.layers, 0);
        let limit = config.geology.as_ref().unwrap().indicators.depth;
        for depth in [limit, limit + 1, -1, 0] {
            let col = &mut fixture.columns[target];
            col.surface.terrain.ground = 143 + depth;
            col.surface.cover = Cover::Cliff;
            col.raw_top = 143 + depth;
            let writes = fixture.indicators().collect();
            assert_eq!(
                writes.len(),
                usize::from((0..=limit).contains(&depth)),
                "target depth {depth}"
            );
            if let Some(w) = writes.first() {
                assert_eq!(
                    (w.y, w.state, usize::from(w.column)),
                    (144 + depth, nugget, target)
                );
            }
        }
        // Keep ground and target unchanged while moving the actual source one layer too deep.
        let window = &mut config.ores[0].windows[0];
        window.min_depth = limit + 1;
        window.max_depth = limit + 1;
        let deep = Tile::build(&config, &region, &ids, origin);
        assert_eq!(
            deep.slice(160, &ids, config.dirt_depth).uniform(),
            Some(BlockId::AIR)
        );
    }

    /// At zero offset even an odd ticket stays home. Only a surviving host can give a clue.
    #[test]
    fn clipped_caves_hosts_and_exposed_ore_cannot_forge_hints() {
        let (rules, mut config) = isolated();
        config.geology.as_mut().unwrap().indicators.offset = 0;
        let ids =
            Palette::try_from((&config, rules.blocks.0.as_ref())).unwrap();
        let region = Region::build(&config, (-1, 0));
        let origin = I64Vec2::new(-32, 0);
        let source = I64Vec2::new(-2, 6);
        let index = 6 * 32 + 30;
        let mut tile =
            Fixture::from((Replay::from((&config, &region, &ids)), origin));
        let veins = tile.replay.intersecting(source, source, false);
        assert_eq!(veins.len(), 1);
        let actual = tile.indicators().collect();
        assert_eq!(actual.len(), 1);
        assert_eq!(usize::from(actual[0].column), index);
        let layers = tile.columns[index].layers.unwrap();
        for (ground, rock, cave) in [
            (160, Rock::Limestone, false),
            (142, Rock::Limestone, false),
            (159, Rock::Granite, false),
            (159, Rock::Limestone, true),
            (143, Rock::Limestone, false),
        ] {
            let mut s = tile.columns[index].surface;
            s.terrain.ground = ground;
            s.cover = Cover::Cliff;
            let hole = cave.then_some(Cave {
                floor: 141,
                roof: 146,
                feature: BlockId::AIR,
            });
            tile.columns[index] = Column::builder()
                .surface(s)
                .raw_top(ground)
                .layers(Some(Layers {
                    rocks: [rock; 3],
                    ..layers
                }))
                .feature(BlockId::AIR)
                .caves([hole, None, None])
                .build();
            let ranked = tile.indicators().ranked(&veins[0]);
            // Only the exposed cell wins, but it is no longer a raw rock support.
            assert_eq!(ranked.len(), usize::from(ground == 143));
            assert!(tile.indicators().collect().is_empty());
        }
        // Make the first rock exactly the ore cell but outside the clue window.
        // The pebble must still describe the host, not the ore or next stratum.
        let rules = &mut config.geology.as_mut().unwrap().indicators;
        rules.loose_one_in = 1;
        rules.depth = 3;
        let mut tile =
            Fixture::from((Replay::from((&config, &region, &ids)), origin));
        let col = &mut tile.columns[index];
        col.surface.cover = Cover::Meadow;
        col.surface.profile = BiomeProfile::get(Biome::Plains);
        col.surface.terrain.ground = 147;
        col.raw_top = col.surface.raw_top(&ids, config.dirt_depth);
        col.layers = Some(Layers {
            smooth: 163,
            cuts: [142, 102],
            rocks: [Rock::Limestone, Rock::Slate, Rock::Granite],
        });
        assert_eq!(col.raw_top, 143);
        assert!(col.winner(source, 143, &veins).is_some());
        let writes = tile.indicators().collect();
        let w = writes
            .iter()
            .find(|w| usize::from(w.column) == index)
            .unwrap();
        assert_eq!((w.y, w.state), (148, ids[Rock::Limestone].loose));
    }

    /// Sharing a state with dirt cannot promote a canyon's terracotta to nugget support.
    #[test]
    fn nugget_support_rejects_terracotta_bound_as_dirt() {
        let (rules, mut config) = limestone();
        let blocks = rules.blocks.0.as_ref();
        config.seed = 20_261_128;
        // Keep five blocks of real terracotta above the shallow, uncapped metal field.
        config.blocks.strata.truncate(1);
        config.blocks.dirt = "horizon:red_terracotta".parse().unwrap();
        let geology = config.geology.as_mut().unwrap();
        geology.mountain = [[Rock::Limestone; 3]; 2];
        geology.indicators.offset = 0;
        geology.indicators.cap = 1024;
        geology.indicators.loose_one_in = 1;
        // Count only sources the shipped clue window can actually report.
        let depth = geology.indicators.depth;
        config.ores.retain(|ore| ore.salt == 1302);
        let window = &mut config.ores[0].windows[0];
        window.min_depth = 12;
        window.max_depth = 20;
        window.size = 14;
        window.density = 1.;
        window.rarity = 1;
        let terrain = crate::TerrainGenerator::new(config, blocks).unwrap();
        let ore = blocks
            .state_by_name("ore_malachite[host=limestone]")
            .unwrap();
        let mut chunks = BTreeMap::new();
        let mut read = |x, y, z| {
            let (pos, local) = ChunkPos::from_world(IVec3::new(x, y, z));
            chunks
                .entry(pos)
                .or_insert_with(|| terrain.generate(pos))
                .get(local)
        };
        let mut counts = BTreeMap::new();
        for (x0, z0) in [(2880, -896), (-2528, -4704), (-5120, -5120)] {
            for z in z0..z0 + 32 {
                for x in x0..x0 + 32 {
                    let surface = terrain.surface_at(x, z);
                    let y = surface.ground;
                    // Count only dry columns with a real buried ore source in range.
                    if surface.water.is_some()
                        || !(1..=depth).any(|d| read(x, y - d, z) == ore)
                    {
                        continue;
                    }
                    let top = blocks.block_of(read(x, y, z)).name.path();
                    let clue = blocks.block_of(read(x, y + 1, z)).name.path();
                    *counts.entry((top, clue)).or_default() += 1;
                }
            }
        }
        println!("dirt=red_terracotta landings: {counts:?}");
        assert_eq!(
            counts,
            BTreeMap::from([
                (("red_terracotta", "loose_limestone"), 949),
                (("veloren_grass", "ground_malachite_nugget"), 1371),
                (("veloren_sand", "ground_malachite_nugget"), 28),
            ])
        );
    }

    /// Rebinding cover roles must neither grant nor remove eligibility for any state.
    #[test]
    fn nugget_support_is_independent_of_cover_roles() {
        let (rules, mut config) = limestone();
        let blocks = rules.blocks.0.as_ref();
        let expected: BTreeSet<_> =
            ["veloren_grass", "veloren_earth", "veloren_sand"]
                .map(|name| format!("horizon:{name}"))
                .into_iter()
                .chain(
                    Rock::ALL.map(|rock| format!("horizon:{}_raw", rock.key())),
                )
                .collect();
        for [grass, dirt, sand] in [
            ["veloren_grass", "veloren_earth", "veloren_sand"],
            ["ore_malachite", "red_terracotta", "granite_gravel"],
            ["veloren_ice", "veloren_snow", "granite_bricks"],
        ] {
            config.blocks.grass = grass.parse().unwrap();
            config.blocks.dirt = dirt.parse().unwrap();
            config.blocks.sand = sand.parse().unwrap();
            let ids = Palette::try_from((&config, blocks)).unwrap();
            // Check the entire registry, including host variants never used as cover.
            let mut eligible = BTreeSet::new();
            for (i, support) in ids.indicator_support.iter().enumerate() {
                let state = BlockId(i as u16);
                if matches!(support, IndicatorSupport::Both) {
                    eligible.insert(blocks.state_name(state));
                }
                // Identify the shipped ores independently of the binder's host check.
                let name = blocks.block_of(state).name.path();
                if name.starts_with("ore_")
                    || matches!(name, "coal_ore" | "iron_ore")
                {
                    assert!(
                        matches!(support, IndicatorSupport::Blocked),
                        "{name}"
                    );
                } else if name.ends_with("_terracotta")
                    || name.ends_with("_gravel")
                    || matches!(name, "gravel" | "veloren_snow" | "veloren_ice")
                {
                    assert!(
                        matches!(support, IndicatorSupport::LooseOnly),
                        "{name}"
                    );
                }
            }
            assert_eq!(eligible, expected, "{grass}, {dirt}, {sand}");
        }
    }

    /// Dry plant votes yield only to nuggets. Water and nonplants veto both kinds of clue.
    #[test]
    fn nuggets_preserve_nonplants_and_submerged_overlays() {
        let (rules, mut config) = isolated();
        config.blocks.flora = Some("horizon:veloren_flora".parse().unwrap());
        config.geology.as_mut().unwrap().indicators.loose_one_in = 1;
        let blocks = rules.blocks.0.as_ref();
        let ids = Palette::try_from((&config, blocks)).unwrap();
        let region = Region::build(&config, (0, 0));
        let mut tile = Fixture::from((
            Replay::from((&config, &region, &ids)),
            I64Vec2::ZERO,
        ));
        let index = 7 * 32;
        let grass = blocks
            .state_by_name("veloren_flora[source_sprite=ShortGrass]")
            .unwrap();
        let reed = blocks
            .state_by_name("veloren_flora[source_sprite=Reed]")
            .unwrap();
        let nugget = ids.ores[0].nugget;
        let loose = Some(ids[Rock::Limestone].loose);
        let mut vote = |cover, feature, water| {
            let col = &mut tile.columns[index];
            col.surface.cover = cover;
            col.surface.terrain.water = water;
            col.feature = feature;
            col.raw_top = col.surface.raw_top(&ids, config.dirt_depth);
            tile.indicators()
                .collect()
                .iter()
                .find(|w| usize::from(w.column) == index)
                .map(|w| w.state)
        };
        for cover in [Cover::Meadow, Cover::Mud, Cover::Sand, Cover::Cliff] {
            assert_eq!(vote(cover, BlockId::AIR, None), nugget);
        }
        for cover in [Cover::Gravel, Cover::Snow, Cover::Ice, Cover::RedRock] {
            assert_eq!(vote(cover, BlockId::AIR, None), loose);
            assert_eq!(vote(cover, grass, None), None);
        }
        for plant in [grass, reed, ids.dead_bush, ids.cactus] {
            assert_eq!(vote(Cover::Meadow, plant, None), nugget);
        }
        for blocked in [
            ids.beach[0],
            ids.beach[1],
            ids.reef[0],
            ids.beehive,
            ids.liana,
            ids.rock,
        ] {
            assert_eq!(vote(Cover::Meadow, blocked, None), None);
        }
        for feature in [BlockId::AIR, reed, ids.reef[0]] {
            assert_eq!(
                vote(Cover::Sand, feature, Some((WaterBody::River, 160))),
                None
            );
        }
    }

    /// A real source on either horizontal world edge must lose an outward vote without wrapping.
    #[test]
    fn overflowing_offsets_never_wrap_or_clamp() {
        let (rules, mut config) = isolated();
        // Smaller custom radii must enumerate exactly their own discs, in Z/X order.
        let mut rates = config.geology.as_ref().unwrap().indicators.clone();
        for (r, count) in [(0, 0), (1, 4), (2, 12), (3, 28)] {
            rates.offset = r;
            assert_eq!(rates.displacement(2), I64Vec2::ZERO);
            let steps: Vec<_> =
                (0..count).map(|i| rates.displacement(2 * i + 1)).collect();
            assert!(
                steps
                    .windows(2)
                    .all(|w| (w[0].y, w[0].x) < (w[1].y, w[1].x))
            );
            assert!(
                steps
                    .iter()
                    .all(|p| (1..=i64::from(r * r))
                        .contains(&p.length_squared()))
            );
            assert_eq!(
                rates.displacement(2 * count + 1),
                rates.displacement(1)
            );
        }
        for (seed, x, z, dx) in
            [(2883, i32::MIN, 5, -3), (3910, i32::MAX, 11, 1)]
        {
            config.seed = seed;
            let ids =
                Palette::try_from((&config, rules.blocks.0.as_ref())).unwrap();
            let region = Region::build(&config, Region::key(x, z));
            let origin = I64Vec2::new(i64::from(x.div_euclid(32) * 32), 0);
            let mut tile =
                Fixture::from((Replay::from((&config, &region, &ids)), origin));
            let source = I64Vec2::new(i64::from(x), i64::from(z));
            let veins = tile.replay.intersecting(source, source, true);
            let vein = veins.iter().find(|v| v.center == source).unwrap();
            let ranked = tile.indicators().ranked(vein);
            assert_eq!(ranked.len(), 1);
            assert_eq!((ranked[0].1, ranked[0].2), (source, 143));
            let bits = hash(seed, source, vein.channel(16));
            let delta = config
                .geology
                .as_ref()
                .unwrap()
                .indicators
                .displacement(bits);
            assert_eq!(delta.x, dx);
            i32::try_from((source + delta).x).expect_err("outward offset");
            assert!(tile.indicators().collect().is_empty());

            // Widen the same body to put geometrically valid columns past the world edge.
            let mut wide = config.clone();
            wide.ores[0].windows[0].size = 10;
            wide.geology.as_mut().unwrap().indicators.cap = 1024;
            let mut wide_tile =
                Fixture::from((Replay::from((&wide, &region, &ids)), origin));
            let veins = wide_tile.replay.intersecting(source, source, true);
            let vein = veins.iter().find(|v| v.center == source).unwrap();
            let ranked = wide_tile.indicators().ranked(vein);
            assert!(ranked.len() > 20);
            assert!(ranked.iter().all(|(_, p, _)| i32::try_from(p.x).is_ok()));
        }
    }

    /// Two real metal cells at different heights can project to one destination.
    /// Priority wins, then the full key, even if the pack order is reversed.
    #[test]
    fn same_point_uses_priority_then_vein_key() {
        let (rules, mut config) = corner();
        let blocks = rules.blocks.0.as_ref();
        let defaults: WorldgenConfig =
            serde_json::from_str(&rules.worldgen.0).unwrap();
        config.ores = defaults
            .ores
            .into_iter()
            .filter(|o| matches!(o.salt, 1302 | 1309))
            .collect();
        let rates = &mut config.geology.as_mut().unwrap().indicators;
        rates.offset = 0;
        rates.cap = 1024;
        rates.loose_one_in = 1;
        for ore in &mut config.ores {
            ore.windows.truncate(1);
            let w = &mut ore.windows[0];
            w.rarity = 1;
            w.density = 1.;
            // Both cells stay inside the 16-block clue window below Y=159.
            w.min_depth = if ore.salt == 1302 { 12 } else { 14 };
            w.max_depth = w.min_depth;
        }
        let region = Region::build(&config, (0, 0));
        let states = ["malachite", "magnetite"].map(|mineral| {
            let ore = blocks
                .state_by_name(&format!("ore_{mineral}[host=limestone]"))
                .unwrap();
            let nugget = blocks
                .state_by_name(&format!("ground_{mineral}_nugget"))
                .unwrap();
            (ore, nugget)
        });
        for priority in [3, 2] {
            config
                .ores
                .iter_mut()
                .find(|o| o.salt == 1309)
                .unwrap()
                .priority = priority;
            let ids = Palette::try_from((&config, blocks)).unwrap();
            let tile = Tile::build(&config, &region, &ids, I64Vec2::ZERO);
            let upper = tile.slice(160, &ids, config.dirt_depth);
            let lower = tile.slice(128, &ids, config.dirt_depth);
            let mut shared = 0;
            for i in 0..1024 {
                let at = |h: usize| {
                    lower.get(LocalPos::from_index(i + 1024 * h).unwrap())
                };
                if at(19) == states[0].0 && at(17) == states[1].0 {
                    let winner = states[usize::from(priority > 2)].1;
                    assert_eq!(
                        upper.get(LocalPos::from_index(i).unwrap()),
                        winner
                    );
                    shared += 1;
                }
            }
            assert!(shared > 0);
            config.ores.reverse();
        }
    }

    /// Deep valleys must expose the middle and bottom rocks even in an ore-free pack.
    #[test]
    fn loose_uses_first_actual_raw_rock() {
        let (rules, mut config) = corner();
        config.ores.clear();
        let geology = config.geology.as_mut().unwrap();
        geology.indicators.loose_one_in = 1;
        geology.basin = [[Rock::Andesite, Rock::Slate, Rock::Granite]; 3];
        geology.top_thickness = [20; 2];
        geology.middle_thickness = [40; 2];
        let blocks = rules.blocks.0.as_ref();
        let ids = Palette::try_from((&config, blocks)).unwrap();
        let region = Region::build(&config, (0, 0));
        let tile = Tile::build(&config, &region, &ids, I64Vec2::ZERO);
        let upper = tile.slice(160, &ids, config.dirt_depth);
        assert_eq!(
            blocks
                .block_of(upper.get(LocalPos::from_index(0).unwrap()))
                .name
                .path(),
            "loose_andesite"
        );
        // Force terrain through both cuts without moving the province datum.
        let mut replay = Replay::from((&config, &region, &ids));
        let veins = VeinIndex::new(I64Vec2::ZERO, vec![]);
        let column = |ground, cover, cave| {
            let mut s = region.surface(&config, I64Vec2::ZERO);
            s.profile = BiomeProfile::get(Biome::Plains);
            s.cover = cover;
            s.terrain.ground = ground;
            let layers = Layers {
                smooth: 200,
                cuts: [180, 140],
                rocks: [Rock::Andesite, Rock::Slate, Rock::Granite],
            };
            Column::builder()
                .surface(s)
                .raw_top(s.raw_top(&ids, config.dirt_depth))
                .layers(Some(layers))
                .feature(BlockId::AIR)
                .caves([cave, None, None])
                .build()
        };
        let floor = ChunkPos::MIN_Y * voxel_chunk::Chunk::SIZE;
        let mut columns = [205, 184, 144]
            .map(|g| column(g, Cover::Meadow, None))
            .into_iter()
            .collect::<Vec<_>>();
        let raw_y = [0, 1, 2].map(|i| columns[i].raw_top);
        assert_eq!(raw_y, [201, 180, 140]);
        columns.extend([
            column(181, Cover::Cliff, None),
            column(184, Cover::Gravel, None),
            column(188, Cover::RedRock, None),
            column(184, Cover::Snow, None),
            column(144, Cover::Ice, None),
            column(
                184,
                Cover::Mud,
                Some(Cave {
                    floor: 178,
                    roof: 182,
                    feature: BlockId::AIR,
                }),
            ),
            column(floor, Cover::Sand, None),
        ]);
        // The cave consumes the entire one-cell slate bed. Skipping its void
        // to the first surviving stone would wrongly display granite.
        columns[8].layers.as_mut().unwrap().cuts = [180, 179];
        // The material just below the world differs from the last playable cell.
        columns.last_mut().unwrap().layers.as_mut().unwrap().cuts =
            [floor - 1, floor - 2];
        let writes = Indicators::builder()
            .origin(I64Vec2::ZERO)
            .replay(&mut replay)
            .columns(&columns)
            .veins(&veins)
            .footprint(&[0; 16])
            .build()
            .collect();
        assert_eq!(writes.len(), columns.len());
        let name = |i: usize| {
            let w = writes.iter().find(|w| usize::from(w.column) == i).unwrap();
            assert_eq!(w.y, columns[i].surface.terrain.ground + 1);
            blocks.block_of(w.state).name.path()
        };
        let loose_names = [0, 1, 2].map(name);
        assert_eq!(
            loose_names,
            ["loose_andesite", "loose_slate", "loose_granite"]
        );
        assert_eq!(
            [3, 4, 5, 6, 7, 8, 9].map(name),
            [
                "loose_andesite",
                "loose_slate",
                "loose_granite",
                "loose_slate",
                "loose_granite",
                "loose_slate",
                "loose_andesite",
            ]
        );
        println!("raw_y={raw_y:?}, loose_names={loose_names:?}");
    }
}
