//! World-addressed ore draws and tile-local candidate lists.
mod shape;

use super::{
    column::Column,
    erosion::Region,
    field::{hash, unit},
    geology::{Layers, Stratigraphy},
    palette::{Deposit, Palette},
    surface::Surface,
};
use crate::{OreConfig, OreWindow, WindowKey, WorldgenConfig};
use glam::I64Vec2;
use shape::Shape;
use std::{cmp::Reverse, ops::RangeInclusive};
use typed_builder::TypedBuilder;
use voxel_chunk::{BiomeTile, Chunk, ChunkPos};

const CELL: i64 = 16;

/// Stable identity and final tie-breaker, independent of the catalog and tile orders.
pub(super) type VeinKey = (u32, i64, i64, WindowKey);

/// One mineral has one opportunity per horizontal cell, regardless of world height.
#[derive(Clone, Copy)]
struct Origin<'a> {
    seed: i32,
    q: I64Vec2,
    ore: &'a OreConfig,
}

/// The purely random part of placement precedes any access to the erosion halo.
struct Draw<'a> {
    window: &'a OreWindow,
    center: I64Vec2,
    depth: i32,
}

impl<'a> Origin<'a> {
    /// Keep each draw independent of the number of other draws, minerals and workers.
    fn hash(self, k: u32) -> u64 {
        hash(
            self.seed,
            self.q,
            (u64::from(self.ore.salt) << 32) | u64::from(k),
        )
    }

    /// Spend a single ticket across the pre-sorted, half-open window intervals.
    fn draw(self) -> Option<Draw<'a>> {
        let ticket = f64::from(unit(self.hash(0)));
        let mut end = 0.;
        let window = self.ore.windows.iter().find(|w| {
            end += 1. / f64::from(w.rarity);
            ticket < end
        })?;
        let offset = |k| (self.hash(k) % CELL.cast_unsigned()) as i64;
        let center = self.q * CELL + I64Vec2::new(offset(1), offset(2));
        // Narrow windows clip the body about its midpoint instead of relocating either end.
        let h = window
            .half_height
            .unwrap_or_else(|| window.thickness.expect("disc thickness") / 2);
        let lo = window.min_depth + h;
        let hi = window.max_depth - h;
        let depth = if lo <= hi {
            lo + (self.hash(3) % u64::from((hi - lo + 1).cast_unsigned()))
                as i32
        } else {
            (window.min_depth + window.max_depth) / 2
        };
        Some(Draw {
            window,
            center,
            depth,
        })
    }
}

/// A detached, immutable body. Keep only this window's states, never the entire host union.
#[derive(Clone, TypedBuilder)]
pub(super) struct Vein {
    pub(super) key: VeinKey,
    priority: u8,
    seed: i32,
    pub(super) center: I64Vec2,
    y: i32,
    smooth: i32,
    pub(super) window: RangeInclusive<i32>,
    #[builder(default)]
    pub(super) mountain: Option<i32>,
    pub(super) deposit: Deposit,
    size: i32,
    reach: i64,
    shape: Shape,
    density: f64,
    density_channel: u64,
}

impl Vein {
    /// Recover an origin channel for column draws without storing extra hashes on cached bodies.
    pub(super) fn channel(&self, k: u32) -> u64 {
        let (salt, z, x, _) = self.key;
        hash(
            self.seed,
            I64Vec2::new(x, z),
            (u64::from(salt) << 32) | u64::from(k),
        )
    }

    /// Higher priority wins first, then the complete signed origin key in ascending order.
    pub(super) fn order(&self) -> (Reverse<u8>, VeinKey) {
        (Reverse(self.priority), self.key)
    }

    /// Eliminate disjoint heights and impossible hosts before sampling a column's geometry.
    #[expect(
        clippy::indexing_slicing,
        reason = "Each layer's rock discriminant addresses a validated deposit slot."
    )]
    pub(super) fn can_replace(
        &self,
        layers: &Layers,
        slice: RangeInclusive<i32>,
    ) -> bool {
        let body = self.heights();
        let low = (*slice.start()).max(*body.start());
        let high = (*slice.end()).min(*body.end());
        if low > high {
            return false;
        }
        // Check the middle run explicitly. Even equal outer rocks can enclose
        // a thin, eligible bed whose endpoints are both inside the slice.
        let [upper, lower] = layers.cuts;
        let [top, middle, bottom] = layers.rocks;
        let allowed = |rock| self.deposit.states[rock as usize].is_some();
        (high > upper && allowed(top))
            || (low <= upper && high > lower && allowed(middle))
            || (low <= lower && allowed(bottom))
    }
}

/// Share the tile's stratigraphy with center samples and any off-tile column probes.
#[derive(TypedBuilder)]
pub(super) struct Replay<'a> {
    // Clues borrow these same rules and bindings while replay owns the mutable strata cache.
    pub(super) config: &'a WorldgenConfig,
    region: &'a Region,
    pub(super) ids: &'a Palette,
    strata: Stratigraphy<'a>,
}

impl<'a> From<(&'a WorldgenConfig, &'a Region, &'a Palette)> for Replay<'a> {
    /// Borrow exactly one region so replay cannot fetch a neighboring tile or region.
    fn from(
        (config, region, ids): (&'a WorldgenConfig, &'a Region, &'a Palette),
    ) -> Self {
        Self::builder()
            .config(config)
            .region(region)
            .ids(ids)
            .strata(Stratigraphy::from((config, region)))
            .build()
    }
}

impl Replay<'_> {
    /// Probe an outside source with its own land anchor, beyond the tile's 5×5 site cache.
    pub(super) fn column(&mut self, p: I64Vec2) -> Column {
        self.column_with(p, self.region.surface(self.config, p))
    }

    /// Share one natural column recipe while allowing tile callers to cache the land sites.
    pub(super) fn column_with(
        &mut self,
        p: I64Vec2,
        surface: Surface,
    ) -> Column {
        Column::builder()
            .surface(surface)
            .raw_top(surface.raw_top(self.ids, self.config.dirt_depth))
            .layers(self.strata.layers(p))
            .feature(surface.scatter(self.config, p, self.ids))
            .caves(surface.caves(self.config, p, self.ids))
            .build()
    }

    /// Anchor the selected body to actual ground without retrying a failed mountain draw.
    #[expect(
        clippy::indexing_slicing,
        reason = "Each validated rock indexes one of nine bound state slots."
    )]
    fn place(
        &self,
        origin: Origin<'_>,
        mut deposit: Deposit,
        draw: Draw<'_>,
    ) -> Option<Vein> {
        let Draw {
            center,
            window,
            depth,
        } = draw;
        let ground = self.region.sample(self.config, center).0.ground;
        let mountain = (window.key == WindowKey::Mountain).then(|| {
            let geology =
                self.config.geology.as_ref().expect("ore requires geology");
            self.config
                .datum()
                .saturating_add(geology.mountain_above_sea)
        });
        if mountain.is_some_and(|limit| ground < limit) {
            return None;
        }
        let union = deposit.states;
        deposit.states = [None; 9];
        for &host in &window.hosts {
            deposit.states[host as usize] = union[host as usize];
        }
        // Keep even a body below the world for whole-vein statistics. Clipping belongs
        // to the query and index and must never change this center or its density seed.
        Some(
            Vein::builder()
                .key((origin.ore.salt, origin.q.y, origin.q.x, window.key))
                .priority(origin.ore.priority)
                .seed(origin.seed)
                .center(center)
                .y(ground - depth)
                .smooth(self.strata.smooth(center))
                .window(ground - window.max_depth..=ground - window.min_depth)
                .mountain(mountain)
                .deposit(deposit)
                .size(window.size)
                .reach(i64::from(window.reach()))
                .shape(origin.shape(window))
                .density(window.density)
                .density_channel(origin.hash(13))
                .build(),
        )
    }

    /// Search all possible owners of a closed rectangle and return contenders in winning order.
    pub(super) fn intersecting(
        &self,
        lo: I64Vec2,
        hi: I64Vec2,
        metals_only: bool,
    ) -> Vec<Vein> {
        let mut veins = Vec::new();
        for (ore, &deposit) in self.config.ores.iter().zip(&self.ids.ores) {
            if metals_only && deposit.nugget.is_none() {
                continue;
            }
            let reach = ore
                .windows
                .iter()
                .map(OreWindow::reach)
                .max()
                .expect("validated windows");
            let pad = I64Vec2::splat(i64::from(reach));
            let first = (lo - pad).div_euclid(I64Vec2::splat(CELL));
            let last = (hi + pad).div_euclid(I64Vec2::splat(CELL));
            for z in first.y..=last.y {
                for x in first.x..=last.x {
                    let origin = Origin {
                        seed: self.config.seed,
                        q: I64Vec2::new(x, z),
                        ore,
                    };
                    let Some(draw) = origin.draw() else { continue };
                    let c = draw.center;
                    // The outermost origin cell can extend past the retained halo.
                    // Only the selected radius and a playable center justify sampling G.
                    let radius = I64Vec2::splat(i64::from(draw.window.reach()));
                    if (c + radius).cmplt(lo).any()
                        || (c - radius).cmpgt(hi).any()
                        || i32::try_from(c.x).is_err()
                        || i32::try_from(c.y).is_err()
                    {
                        continue;
                    }
                    if let Some(vein) = self.place(origin, deposit, draw) {
                        veins.push(vein);
                    }
                }
            }
        }
        // Off-tile clues consume this list directly, with one entry per complete origin key.
        veins.sort_unstable_by_key(Vein::order);
        veins.dedup_by_key(|v| v.key);
        veins
    }
}

/// Store a contiguous run of ordered candidate indices per column, with no per-column allocations.
#[derive(TypedBuilder)]
pub(super) struct VeinIndex {
    veins: Box<[Vein]>,
    offsets: Box<[u32]>,
    indices: Box<[u32]>,
    pub(super) layers: u128,
}

impl VeinIndex {
    /// Discard external probes and mark only world layers touched by the clipped bounding boxes.
    pub(super) fn new(origin: I64Vec2, mut veins: Vec<Vein>) -> Self {
        let hi = origin + I64Vec2::splat(i64::from(Chunk::SIZE - 1));
        veins.retain(|v| {
            let (min, max) = v.bounds();
            min.cmple(hi).all()
                && max.cmpge(origin).all()
                && !v.heights().is_empty()
        });
        // A single replay is already ordered. Merging several external queries
        // can introduce duplicates and disturb priority at the join.
        if !veins.is_sorted_by_key(Vein::order) {
            veins.sort_unstable_by_key(Vein::order);
        }
        veins.dedup_by_key(|v| v.key);
        let mut layers = 0;
        for vein in &veins {
            let heights = vein.heights();
            for y in heights.start().div_euclid(Chunk::SIZE)
                ..=heights.end().div_euclid(Chunk::SIZE)
            {
                layers |= 1_u128 << (y - ChunkPos::MIN_Y);
            }
        }
        let mut offsets = Vec::new();
        let mut indices = Vec::new();
        if !veins.is_empty() {
            offsets.reserve_exact(BiomeTile::CELLS + 1);
            offsets.push(0);
            for z in 0..Chunk::SIZE {
                for x in 0..Chunk::SIZE {
                    let p = origin + I64Vec2::new(x.into(), z.into());
                    for (index, v) in veins.iter().enumerate() {
                        if (p - v.center).abs().max_element() <= v.reach {
                            indices.push(index as u32);
                        }
                    }
                    // At most 36 cells per distinct u16 block and 1024 columns fit in u32.
                    offsets.push(indices.len() as u32);
                }
            }
        }
        Self::builder()
            .veins(veins.into_boxed_slice())
            .offsets(offsets.into_boxed_slice())
            .indices(indices.into_boxed_slice())
            .layers(layers)
            .build()
    }

    /// Yield the clipped footprints in winning order. Reject a whole body
    /// by height before testing any of its columns or drawing shape noise.
    pub(super) fn columns_in_slice(
        &self,
        origin: I64Vec2,
        y: i32,
    ) -> impl Iterator<Item = (usize, I64Vec2, &Vein)> {
        let last = origin + I64Vec2::splat(i64::from(Chunk::SIZE - 1));
        self.veins
            .iter()
            .filter(move |vein| {
                let heights = vein.heights();
                *heights.end() >= y && *heights.start() < y + Chunk::SIZE
            })
            .flat_map(move |vein| {
                // Clip in wide world coordinates before narrowing, even at either i32 edge.
                let (lo, hi) = vein.bounds();
                let lo = lo.max(origin);
                let hi = hi.min(last);
                (lo.y..=hi.y).flat_map(move |z| {
                    let row = (z - origin.y) * i64::from(Chunk::SIZE);
                    (lo.x..=hi.x).map(move |x| {
                        let index =
                            (row + x - origin.x).cast_unsigned() as usize;
                        (index, I64Vec2::new(x, z), vein)
                    })
                })
            })
    }

    /// Iterate only the boxes covering this column, preserving the global tie-break order.
    #[expect(
        clippy::indexing_slicing,
        reason = "Offsets bound the index buffer and every index was emitted from this vein list."
    )]
    pub(super) fn at(
        &self,
        column: usize,
    ) -> impl Iterator<Item = &Vein> + Clone {
        let run: &[u32] = if self.offsets.is_empty() {
            &[]
        } else {
            &self.indices[self.offsets[column] as usize
                ..self.offsets[column + 1] as usize]
        };
        run.iter().map(|&i| &self.veins[i as usize])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Biome, Rock, WaterBody,
        regional::{
            PROBE_REACH, Terrain,
            column::Tile,
            erosion::REGION,
            profile::{BiomeProfile, Cover},
        },
    };
    // Count complete keyed deposits here so the game needs no public survey API.
    use glam::IVec3;
    use std::{
        collections::{BTreeMap, BTreeSet, HashSet},
        ops::Range,
        path::Path,
    };
    use voxel_assets::ContentRules;
    use voxel_block::{BlockId, BlockRegistry};
    use voxel_chunk::LocalPos;

    /// Load the actual host and decoration roles once per independent terrain fixture.
    fn pack() -> (ContentRules, WorldgenConfig) {
        let rules = ContentRules::load_dir(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/content"),
        )
        .expect("shipped materials");
        let config =
            serde_json::from_str(&rules.worldgen.0).expect("shipped geology");
        (rules, config)
    }

    /// Check the specified draw vectors before terrain, host, altitude and density filtering.
    #[test]
    fn veins_origin_vectors() {
        let config: WorldgenConfig = serde_json::from_str(include_str!(
            "../../../../../assets/content/data/horizon/worldgen/settings.json"
        ))
        .unwrap();
        assert_eq!(
            hash(20261128, I64Vec2::new(-2, -1), 1305_u64 << 32),
            0x057ebd86ea30c780
        );
        let draws = [(1305, -2, -1), (1305, -32, 31), (1301, 31, 31)].map(
            |(salt, x, z)| {
                let ore = config.ores.iter().find(|o| o.salt == salt).unwrap();
                let draw = Origin {
                    seed: config.seed,
                    q: I64Vec2::new(x, z),
                    ore,
                }
                .draw()
                .unwrap();
                (draw.center.x, draw.center.y, draw.depth)
            },
        );
        // Depths fall inside the halved TERRAIN_REVISION 14 depth windows.
        assert_eq!(draws, [(-19, -3, 11), (-499, 508, 9), (503, 500, 10)]);
        let pipe =
            &config.ores.iter().find(|o| o.salt == 1321).unwrap().windows[0];
        assert_eq!((pipe.reach(), PROBE_REACH), (10, 63));

        // The high 24 bits are exactly 2048. The boundary belongs to the second
        // interval, or to no draw at all if the second window is removed.
        let mut ore = config.ores.into_iter().find(|o| o.salt == 1305).unwrap();
        ore.windows[0].rarity = 8192;
        let key = |ore: &OreConfig| {
            Origin {
                seed: 347011,
                q: I64Vec2::ZERO,
                ore,
            }
            .draw()
            .map(|d| d.window.key)
        };
        assert_eq!(key(&ore), Some(WindowKey::Deep));
        ore.windows.truncate(1);
        assert_eq!(key(&ore), None);
        // A narrow, odd-sum interval falls back to its lower midpoint.
        ore.windows[0].rarity = 1;
        ore.windows[0].min_depth = 39;
        ore.windows[0].max_depth = 42;
        assert_eq!(
            Origin {
                seed: 347011,
                q: I64Vec2::ZERO,
                ore: &ore
            }
            .draw()
            .unwrap()
            .depth,
            40
        );
    }

    /// Reject a selected mountain window below the threshold without moving it to another band.
    #[test]
    fn veins_mountain_center_and_column_use_the_same_threshold() {
        let (rules, mut config) = pack();
        config.detail_frequency = 0.;
        config.mountain_frequency = 0.;
        config.cave_threshold = 0.;
        config.ores.retain(|o| o.salt == 1303);
        let w = &mut config.ores[0].windows[0];
        w.rarity = 2;
        w.density = 1.;
        w.min_depth = 80;
        w.max_depth = 88;
        // A second window makes an erroneous fallback observable. Its smaller
        // footprint must not grow to the mountain window's search radius.
        let mut normal = w.clone();
        normal.key = WindowKey::Normal;
        normal.size = 4;
        config.ores[0].windows.insert(0, normal);
        let ids =
            Palette::try_from((&config, rules.blocks.0.as_ref())).unwrap();
        // Straddle the mountain window's ground threshold above the sea datum.
        let sea = config.sea_level.unwrap();
        let threshold =
            sea + config.geology.as_ref().unwrap().mountain_above_sea;
        for height in [threshold - 1, threshold] {
            config.height_spline = vec![[0., (height - sea) as f32]];
            let region = Region::build(&config, (0, 0));
            let mut replay = Replay::from((&config, &region, &ids));
            let veins =
                replay.intersecting(I64Vec2::ZERO, I64Vec2::splat(31), true);
            let ordinary = (1303, 0, 1, WindowKey::Normal);
            let small = veins.iter().find(|v| v.key == ordinary).unwrap();
            let outside = small.center + 5 * I64Vec2::X;
            assert!(
                !replay
                    .intersecting(outside, outside, true)
                    .iter()
                    .any(|v| v.key == ordinary)
            );
            let selected = veins.iter().find(|v| v.key.1 == 0 && v.key.2 == 0);
            if height < threshold {
                assert!(selected.is_none());
                continue;
            }
            let vein = selected.unwrap();
            assert_eq!(vein.key.3, WindowKey::Mountain);
            let rim = vein.center + 9 * I64Vec2::X;
            assert!(
                replay
                    .intersecting(rim, rim, true)
                    .iter()
                    .any(|v| v.key == vein.key)
            );
            let p = vein.center + I64Vec2::X;
            let mut column = replay.column_with(p, region.surface(&config, p));
            assert_eq!(column.surface.terrain.ground, threshold);
            assert_eq!(vein.y, 125);
            assert_eq!(column.winner(p, 125, [vein]).unwrap().0, vein.key);
            column.surface.terrain.ground = threshold - 1;
            assert_eq!(column.winner(p, 125, [vein]), None);
        }
    }

    /// Keep thin dry foundations intact, but let a cliff expose ore directly on its face.
    #[test]
    fn veins_respect_cover_and_dry_foundations() {
        let (rules, mut config) = pack();
        config.height_spline = vec![[0., -3.]];
        config.mountain_frequency = 0.;
        config.detail_frequency = 0.;
        config.cave_threshold = 0.;
        config.dirt_depth = 0;
        config.geology.as_mut().unwrap().basin = [[Rock::Granite; 3]; 3];
        config.ores.retain(|o| o.salt == 1306);
        let w = &mut config.ores[0].windows[0];
        w.rarity = 1;
        w.density = 1.;
        w.min_depth = 0;
        w.max_depth = 6;
        // Keep the body tall enough to reach below the depth window at its center.
        w.half_height = Some(10);
        let ids =
            Palette::try_from((&config, rules.blocks.0.as_ref())).unwrap();
        let region = Region::build(&config, (0, 0));
        let mut replay = Replay::from((&config, &region, &ids));
        let veins =
            replay.intersecting(I64Vec2::ZERO, I64Vec2::splat(31), true);
        let vein = veins.iter().find(|v| v.key.1 == 0 && v.key.2 == 0).unwrap();
        let p = vein.center;
        let mut s = region.surface(&config, p);
        s.profile = BiomeProfile::get(Biome::Plains);
        s.terrain.water = None;
        let ground = s.terrain.ground;
        assert_eq!(vein.y, ground - 3);
        for cover in [Cover::Meadow, Cover::Mud, Cover::Sand, Cover::Gravel] {
            s.cover = cover;
            let dry = replay.column_with(p, s);
            assert_eq!(dry.raw_top, ground - 1);
            assert!(dry.winner(p, ground - 3, [vein]).is_some());
            for y in ground - 2..=ground {
                assert!(vein.hits(p, y, ground));
                assert!(dry.winner(p, y, [vein]).is_none(), "{cover:?} at {y}");
            }
        }
        s.cover = Cover::Cliff;
        let cliff = replay.column_with(p, s);
        assert!(cliff.winner(p, ground, [vein]).is_some());
        assert_eq!(cliff.winner(p, ground + 1, [vein]), None);
        assert!(vein.hits(p, ground - 7, ground));
        assert_eq!(cliff.winner(p, ground - 7, [vein]), None);
        s.cover = Cover::Sand;
        s.terrain.water = Some((WaterBody::Ocean, ground + 3));
        let wet = replay.column_with(p, s);
        assert!(wet.winner(p, ground - 1, [vein]).is_some());
        assert_eq!(wet.winner(p, ground, [vein]), None);
    }

    /// A maximum-radius outer competitor must fit the same local stencil at both signed corners.
    #[test]
    fn veins_clip_centers_and_layers_before_indexing() {
        let (rules, mut config) = pack();
        config.mountain_frequency = 0.;
        config.detail_frequency = 0.;
        config.height_spline = vec![[0., -3.]];
        config.geology.as_mut().unwrap().basin = [[Rock::Limestone; 3]; 3];
        config.cave_threshold = 0.;
        config.tree_chance = 0.;
        config.ruins = None;
        config.ores.retain(|o| o.salt == 1312);
        let w = &mut config.ores[0].windows[0];
        w.rarity = 1;
        w.density = 1.;
        // Center every disc on the world floor below the flat surface at sea - 3.
        let floor_y = ChunkPos::MIN_Y * Chunk::SIZE;
        let top_y = ChunkPos::MAX_Y * Chunk::SIZE - 1;
        let depth = config.sea_level.unwrap() - 3 - floor_y;
        w.min_depth = depth;
        w.max_depth = depth;
        let ids =
            Palette::try_from((&config, rules.blocks.0.as_ref())).unwrap();
        for edge in [i32::MIN, -512, 0, 511, i32::MAX] {
            let region = Region::build(&config, Region::key(edge, edge));
            let mut replay = Replay::from((&config, &region, &ids));
            let p = I64Vec2::splat(i64::from(edge));
            let origin = p.div_euclid(I64Vec2::splat(32)) * 32;
            let hi = origin + I64Vec2::splat(31);
            // A fully expanded query stresses both ends of the region's probe budget.
            let all = replay.intersecting(
                origin - I64Vec2::splat(31),
                hi + I64Vec2::splat(31),
                false,
            );
            assert!(!all.is_empty());
            assert!(all.iter().all(|v| i32::try_from(v.center.x).is_ok()
                && i32::try_from(v.center.y).is_ok()
                && v.y == floor_y));
            assert!(replay.intersecting(origin, hi, true).is_empty());
            let mut expected = Vec::new();
            for z in p.y.div_euclid(16) - 2..=p.y.div_euclid(16) + 2 {
                for x in p.x.div_euclid(16) - 2..=p.x.div_euclid(16) + 2 {
                    let q = I64Vec2::new(x, z);
                    let offset = |k: u64| {
                        (hash(config.seed, q, (1312 << 32) | k) % 16) as i64
                    };
                    let c = 16 * q + I64Vec2::new(offset(1), offset(2));
                    if (c - p).abs().max_element() <= 32
                        && i32::try_from(c.x).is_ok()
                        && i32::try_from(c.y).is_ok()
                    {
                        expected.push((1312, z, x, WindowKey::Normal));
                    }
                }
            }
            let mut duplicated = all.clone();
            duplicated.extend(all.iter().rev().cloned());
            let index = VeinIndex::new(origin, duplicated);
            let local = p - origin;
            let column = usize::try_from(local.y * 32 + local.x).unwrap();
            assert_eq!(index.layers, 1);
            assert_eq!(
                index.at(column).map(|v| v.key).collect::<Vec<_>>(),
                expected
            );
            assert!(!expected.is_empty());
            // Compare the real bottom slice with a point scan through the entire
            // expanded list. No wrapped center beyond an i32 edge may contribute.
            let tile = Tile::build(&config, &region, &ids, origin);
            let floor = tile.slice(floor_y, &ids, config.dirt_depth);
            let mut hits = 0;
            for i in 0..BiomeTile::CELLS {
                let p = origin + I64Vec2::new((i % 32) as i64, (i / 32) as i64);
                let col = replay.column_with(p, region.surface(&config, p));
                let expected = col.winner(p, floor_y, &all);
                hits += usize::from(expected.is_some());
                let raw = ids[Rock::Limestone].raw;
                assert_eq!(
                    floor.get(LocalPos::from_index(i).unwrap()),
                    expected.map_or(raw, |(_, id)| id)
                );
                assert_eq!(
                    floor.get(
                        LocalPos::from_index(i + BiomeTile::CELLS).unwrap()
                    ),
                    raw
                );
            }
            assert!(hits > 0);
            assert_eq!(
                tile.slice(top_y + 1 - Chunk::SIZE, &ids, config.dirt_depth),
                Chunk::Uniform(voxel_block::BlockId::AIR)
            );
            // A completely clipped draw still counts for statistics, but must cause no slice work.
            let mut below = replay.intersecting(origin, hi, false);
            assert!(!below.is_empty());
            for v in &mut below {
                v.y = floor_y - 22;
                v.window = v.y..=v.y;
            }
            let empty = VeinIndex::new(origin, below);
            assert_eq!(empty.layers, 0);
            assert!(empty.at(column).next().is_none());
            let mut above = replay.intersecting(origin, hi, false);
            for v in &mut above {
                v.y = top_y;
                v.window = top_y..=top_y + 7;
            }
            assert_eq!(
                VeinIndex::new(origin, above).layers,
                1_u128 << (ChunkPos::MAX_Y - ChunkPos::MIN_Y - 1)
            );
        }
    }
    /// A non-host at both ends of a slice must not hide a two-block valid middle bed.
    #[test]
    fn veins_keep_thin_hosts_between_ineligible_endpoints() {
        let (rules, mut config) = pack();
        config.mountain_frequency = 0.;
        config.detail_frequency = 0.;
        // Pin the smoothed surface at Y=136, putting the thin bed inside the Y=96 slice.
        config.height_spline =
            vec![[0., (136 - config.sea_level.unwrap()) as f32]];
        config.cave_threshold = 0.;
        config.tree_chance = 0.;
        config.ruins = None;
        let geology = config.geology.as_mut().unwrap();
        geology.basin = [[Rock::Granite, Rock::Limestone, Rock::Granite]; 3];
        geology.top_thickness = [28; 2];
        geology.middle_thickness = [2; 2];
        config.ores.retain(|o| o.salt == 1320);
        let w = &mut config.ores[0].windows[0];
        w.density = 1.;
        w.rarity = 1;
        w.min_depth = 14;
        w.max_depth = 42;
        let ids =
            Palette::try_from((&config, rules.blocks.0.as_ref())).unwrap();
        let region = Region::build(&config, (0, 0));
        let replay = Replay::from((&config, &region, &ids));
        let veins =
            replay.intersecting(I64Vec2::ZERO, I64Vec2::splat(31), false);
        let v = veins.iter().find(|v| v.key.1 == 0 && v.key.2 == 0).unwrap();
        let layers = Layers {
            smooth: 136,
            cuts: [108, 106],
            rocks: [Rock::Granite, Rock::Limestone, Rock::Granite],
        };
        assert!(!v.can_replace(&layers, 96..=106));
        assert!(v.can_replace(&layers, 107..=107));
        assert!(v.can_replace(&layers, 108..=108));
        assert!(!v.can_replace(&layers, 109..=127));
        assert!(v.can_replace(&layers, 96..=127));
        let deeper = Layers {
            cuts: [0, -2],
            ..layers
        };
        assert!(!v.can_replace(&deeper, -32..=31));
        let tile = Tile::build(&config, &region, &ids, I64Vec2::ZERO);
        let chunk = tile.slice(96, &ids, config.dirt_depth);
        let ore = rules
            .blocks
            .0
            .state_by_name("ore_lapis_lazuli[host=limestone]")
            .unwrap();
        let mut hits = [0; 2];
        for i in 0..Chunk::VOLUME {
            let local = LocalPos::from_index(i).unwrap();
            let y = 96 + local.as_ivec3().y;
            let id = chunk.get(local);
            if id == ore {
                assert!((107..=108).contains(&y));
                hits[usize::from(y == 108)] += 1;
            } else {
                assert_eq!(id, ids[layers.rock_at(y)].raw);
            }
        }
        assert!(hits.into_iter().all(|n| n > 0));
    }

    /// The shipped lignite disc crosses a region corner and a province boundary.
    /// TERRAIN_REVISION 14 places such a disc at the corner (0, -1024).
    #[test]
    fn veins_one_natural_disc_crosses_provinces() {
        let (rules, config) = pack();
        let blocks = rules.blocks.0.as_ref();
        let ids = Palette::try_from((&config, blocks)).unwrap();
        let corner = I64Vec2::new(0, -2 * i64::from(REGION));
        let reference = Region::build(&config, (-1, -3));
        let mut replay = Replay::from((&config, &reference, &ids));
        // One broad query deliberately covers the entire seam from the negative region.
        let all = replay.intersecting(
            corner - I64Vec2::splat(32),
            corner + I64Vec2::splat(31),
            false,
        );
        let mut bodies =
            BTreeMap::<VeinKey, (BTreeSet<Rock>, u8, usize)>::new();
        for (quadrant, (x, z)) in
            [(-1, -1), (0, -1), (-1, 0), (0, 0)].into_iter().enumerate()
        {
            let origin = corner + I64Vec2::new(x, z) * 32;
            let region = Region::build(
                &config,
                Region::key(origin.x as i32, origin.y as i32),
            );
            let tile = Tile::build(&config, &region, &ids, origin);
            let chunk = tile.slice(128, &ids, config.dirt_depth);
            for i in 0..BiomeTile::CELLS {
                let p = origin + I64Vec2::new((i % 32) as i64, (i / 32) as i64);
                let column =
                    replay.column_with(p, reference.surface(&config, p));
                for row in 0..32 {
                    let y = 128 + row as i32;
                    let local =
                        LocalPos::from_index(i + row * BiomeTile::CELLS)
                            .unwrap();
                    let id = chunk.get(local);
                    if let Some((key, ore)) = column.winner(p, y, &all) {
                        assert_eq!(id, ore, "at {p}, {y}");
                        let host = column.layers.unwrap().rock_at(y);
                        assert_eq!(
                            blocks.property(id, "host"),
                            Some(host.key())
                        );
                        let (rocks, tiles, hits) =
                            bodies.entry(key).or_default();
                        rocks.insert(host);
                        *tiles |= 1 << quadrant;
                        *hits += 1;
                    } else {
                        assert_eq!(
                            blocks.property(id, "host"),
                            None,
                            "at {p}, {y}"
                        );
                    }
                }
            }
        }
        println!("natural winners {bodies:?}");
        assert!(bodies.iter().any(|(key, (rocks, mask, _))| key
            == &(1311, -64, 0, WindowKey::Normal)
            && rocks.contains(&Rock::Shale)
            && rocks.contains(&Rock::Limestone)
            && *mask == 0b1111));
    }

    /// Compute nearest ranks after excluding fully clipped bodies from the sample.
    fn quantiles(sizes: &mut [usize]) -> (Option<usize>, Option<usize>, usize) {
        sizes.sort_unstable();
        let empty = sizes.partition_point(|&n| n == 0);
        let nonempty = &sizes[empty..];
        let rank = |tenths: usize| {
            let n = (nonempty.len() * tenths).div_ceil(10);
            n.checked_sub(1).map(|index| nonempty[index])
        };
        (rank(5), rank(9), empty)
    }

    /// Empty veins remain candidates but never contribute to the nearest ranks.
    #[test]
    fn nonempty_vein_ranks() {
        let (median, p90, empty) =
            quantiles(&mut [10, 0, 7, 3, 8, 4, 5, 9, 0, 2, 6, 1]);
        assert_eq!((median, p90, empty), (Some(5), Some(9), 2));
        let (no_samples, high, empty) = quantiles(&mut [0, 0]);
        assert_eq!(no_samples, None);
        assert_eq!((high, empty), (None, 2));
        assert_eq!(quantiles(&mut []), (None, None, 0));
        assert_eq!(quantiles(&mut [2, 3, 1]), (Some(2), Some(3), 0));
    }

    /// Count disconnected fragments without treating a shared edge or corner as a face.
    fn components(cells: &[IVec3]) -> usize {
        let mut pending: HashSet<_> = cells.iter().copied().collect();
        assert_eq!(pending.len(), cells.len(), "counted a winner twice");
        let mut stack = Vec::new();
        let mut count = 0;
        for &cell in cells {
            if !pending.remove(&cell) {
                continue;
            }
            count += 1;
            stack.push(cell);
            while let Some(p) = stack.pop() {
                for axis in [IVec3::X, IVec3::Y, IVec3::Z] {
                    for next in [p - axis, p + axis] {
                        if pending.remove(&next) {
                            stack.push(next);
                        }
                    }
                }
            }
        }
        count
    }

    /// A seam and two layer boundaries must not split a run, but diagonal contact must.
    #[test]
    fn vein_components_cross_signed_boundaries() {
        let a = IVec3::new(-513, -1, 31);
        let b = a + IVec3::X;
        let c = b + IVec3::Y;
        let d = c + IVec3::Z;
        let isolated = d + IVec3::ONE;
        let cells = [c, isolated, a, d, b, isolated + IVec3::X + IVec3::Y];
        assert_eq!(components(&cells), 3);
        assert_eq!(components(&[]), 0);
    }

    /// Each metal must produce actual nuggets over its own vein, including the normally deep ones.
    #[test]
    fn controlled_nuggets_have_matching_winners() {
        let (rules, mut config) = pack();
        let blocks = rules.blocks.0.as_ref();
        // This fixture has shallow primary draws for each mineral in the origin tile.
        config.seed = 0;
        config.height_spline = vec![[0., 160.]];
        config.continent_frequency = 0.;
        config.mountain_frequency = 0.;
        config.detail_frequency = 0.;
        config.cave_threshold = 0.;
        config.tree_chance = 0.;
        config.blocks.flora = None;
        config.ruins = None;
        let catalog = std::mem::take(&mut config.ores);
        let mut witnessed = BTreeSet::new();
        for mut ore in catalog.into_iter().filter(|o| o.nugget.is_some()) {
            let geology = config.geology.as_mut().unwrap();
            let host = ore.windows[0].hosts[0];
            for sequence in geology
                .mountain
                .iter_mut()
                .chain(&mut geology.craton)
                .chain(&mut geology.basin)
            {
                *sequence = [host; 3];
            }
            // Isolate each clue over a shallow, one-cell cluster with an unambiguous owner.
            geology.indicators.offset = 0;
            geology.indicators.one_in = 1;
            // Keep every declared host and deep window valid during normal compilation.
            for secondary in ore.windows.iter_mut().skip(1) {
                secondary.rarity = u32::MAX;
            }
            let window = &mut ore.windows[0];
            window.rarity = 2;
            window.density = 1.;
            window.size = 1;
            window.half_height = Some(1);
            window.min_depth = 14;
            window.max_depth = 14;
            let nugget = blocks.default_state(
                blocks.block_by_id(ore.nugget.as_ref().unwrap()).unwrap(),
            );
            config.ores = vec![ore];
            let terrain = Terrain::new(config.clone(), blocks).unwrap();
            let ids = &terrain.palette;
            let region = Region::build(&terrain.config, (0, 0));
            let tile =
                Tile::build(&terrain.config, &region, ids, I64Vec2::ZERO);
            let mut replay = Replay::from((&terrain.config, &region, ids));
            let veins =
                replay.intersecting(I64Vec2::ZERO, I64Vec2::splat(31), false);
            let surface = tile.slice(288, ids, config.dirt_depth);
            let source = tile.slice(256, ids, config.dirt_depth);
            let mut hits = 0;
            surface.for_each_matching(
                |id| id == nugget,
                |pos, _| {
                    let p = pos.as_ivec3();
                    let xz = I64Vec2::new(p.x.into(), p.z.into());
                    let g = tile.at(p.x, p.z).terrain.ground;
                    assert_eq!(288 + p.y, g + 1);
                    let cell = IVec3::new(p.x, g - 14, p.z);
                    let id = source.get(ChunkPos::from_world(cell).1);
                    assert_eq!(blocks.block_of(id).name, config.ores[0].block);
                    assert_eq!(blocks.property(id, "host"), Some(host.key()));
                    let (key, winner) =
                        replay.column(xz).winner(xz, cell.y, &veins).unwrap();
                    assert_eq!((key.0, winner), (config.ores[0].salt, id));
                    assert!(
                        veins.iter().any(|v| v.key == key && v.center == xz)
                    );
                    hits += 1;
                },
            );
            assert!(hits > 0, "{}", config.ores[0].block);
            println!(
                "controlled {} host={} nuggets={hits}",
                config.ores[0].block,
                host.key()
            );
            witnessed.insert(nugget);
        }
        assert_eq!(witnessed.len(), 10);
    }

    /// Candidate sizes retain zeros until reporting so disjoint seeds can be pooled exactly.
    #[derive(Default)]
    struct Distribution {
        sizes: Vec<usize>,
        hosts: BTreeMap<Rock, usize>,
        fragments: usize,
    }

    impl Distribution {
        /// Pool independent observations without averaging ranks or merging identical seed-local keys.
        fn extend(&mut self, other: &Self) {
            self.sizes.extend_from_slice(&other.sizes);
            for (&host, &count) in &other.hosts {
                *self.hosts.entry(host).or_default() += count;
            }
            self.fragments += other.fragments;
        }

        /// Show every window, including those with no draws or only empty bodies.
        fn report(&mut self, label: &str) {
            let (median, p90, empty) = quantiles(&mut self.sizes);
            let rank = |n: Option<usize>| {
                n.map_or_else(|| "无样本".to_owned(), |n| n.to_string())
            };
            let candidates = self.sizes.len();
            let cells = self.sizes.iter().sum::<usize>();
            assert_eq!(cells, self.hosts.values().sum::<usize>());
            assert!((candidates - empty..=cells).contains(&self.fragments));
            println!(
                "{label} candidates={candidates} empty={empty} nonempty={} cells={cells} median={} p90={} fragments={} hosts={:?}",
                candidates - empty,
                rank(median),
                rank(p90),
                self.fragments,
                self.hosts,
            );
        }
    }

    type Window = (u32, WindowKey);

    /// Keep both connected ore by mineral and fragments separated by vein key.
    #[derive(Default)]
    struct Totals {
        windows: BTreeMap<Window, Distribution>,
        joined: BTreeMap<u32, usize>,
    }

    impl Totals {
        /// Join only matching minerals within a single world, never across independent seeds.
        fn finish(&mut self, bodies: BTreeMap<VeinKey, Vec<IVec3>>) {
            let mut minerals = BTreeMap::<u32, Vec<IVec3>>::new();
            for ((salt, _, _, key), cells) in bodies {
                let stats = self.windows.entry((salt, key)).or_default();
                stats.sizes.push(cells.len());
                stats.fragments += components(&cells);
                minerals.entry(salt).or_default().extend(cells);
            }
            for (salt, cells) in minerals {
                self.joined.insert(salt, components(&cells));
            }
        }

        /// Pool full vein sizes while preserving seed-local connectivity.
        fn merge(&mut self, other: Self) {
            for (key, window) in other.windows {
                self.windows.entry(key).or_default().extend(&window);
            }
            for (salt, count) in other.joined {
                *self.joined.entry(salt).or_default() += count;
            }
        }

        /// Include zero-count hosts and windows, using only complete keyed veins for ranks.
        fn report(&mut self, config: &WorldgenConfig, label: &str) {
            for ore in &config.ores {
                let mut mineral = Distribution::default();
                for window in &ore.windows {
                    let stats =
                        self.windows.entry((ore.salt, window.key)).or_default();
                    for &host in &window.hosts {
                        stats.hosts.entry(host).or_default();
                    }
                    stats.report(&format!(
                        "{label} window={} {}",
                        ore.block.path(),
                        window.key
                    ));
                    mineral.extend(stats);
                }
                let joined = self.joined.get(&ore.salt).copied().unwrap_or(0);
                assert!(joined <= mineral.fragments);
                mineral.report(&format!(
                    "{label} mineral={} components={joined}",
                    ore.block.path()
                ));
            }
        }
    }

    /// Evidence still missing across all worlds, never a per-seed quota.
    #[derive(Clone)]
    struct Missing {
        windows: BTreeSet<Window>,
        provinces: BTreeSet<[Rock; 3]>,
        pebbles: BTreeSet<Rock>,
    }

    impl From<&WorldgenConfig> for Missing {
        /// Require real evidence for each configured sequence, window and pebble.
        fn from(config: &WorldgenConfig) -> Self {
            let geology = config.geology.as_ref().unwrap();
            Self {
                windows: config
                    .ores
                    .iter()
                    .flat_map(|ore| {
                        ore.windows.iter().map(move |w| (ore.salt, w.key))
                    })
                    .collect(),
                provinces: geology
                    .mountain
                    .into_iter()
                    .chain(geology.basin)
                    .chain(geology.craton)
                    .collect(),
                pebbles: BTreeSet::from(Rock::ALL),
            }
        }
    }

    /// Dry exposure and bare-column rolls explain natural zeros in deeply incised strata.
    #[derive(Default)]
    struct Pebbles {
        dry: usize,
        rolls: usize,
        placed: Option<(usize, IVec3)>,
    }

    /// The inner square is excluded on supplemental runs. Its contenders still participate.
    #[derive(TypedBuilder)]
    struct Census {
        band: Range<i32>,
        wanted: Missing,
        #[builder(default)]
        bodies: BTreeMap<VeinKey, Vec<IVec3>>,
        #[builder(default)]
        totals: Totals,
        #[builder(default)]
        examples: BTreeMap<Window, (i32, String)>,
        #[builder(default)]
        provinces: BTreeMap<[Rock; 3], IVec3>,
        #[builder(default)]
        pebbles: BTreeMap<Rock, Pebbles>,
        #[builder(default)]
        nuggets: BTreeMap<u32, usize>,
        #[builder(default)]
        checks: (usize, usize),
    }

    impl Census {
        /// In a half-open square the column opposite zero is -1, not +1.
        fn owns(&self, p: I64Vec2) -> bool {
            let extent = p.max(-p - I64Vec2::ONE).max_element();
            self.band.contains(&(extent as i32))
        }

        /// Group aligned tiles by their actual region, including both sides of each 32-cell rim.
        fn scan(
            mut self,
            config: WorldgenConfig,
            blocks: &BlockRegistry,
        ) -> Self {
            let terrain = Terrain::new(config, blocks).unwrap();
            let config = &terrain.config;
            let mut regions = BTreeMap::<_, Vec<_>>::new();
            let limit = self.band.end + Chunk::SIZE;
            let inner = self.band.start - Chunk::SIZE;
            for z in (-limit..limit).step_by(Chunk::SIZE as usize) {
                for x in (-limit..limit).step_by(Chunk::SIZE as usize) {
                    if (-inner..inner).contains(&x)
                        && (-inner..inner).contains(&z)
                    {
                        continue;
                    }
                    regions
                        .entry(Region::key(x, z))
                        .or_default()
                        .push(I64Vec2::new(x.into(), z.into()));
                }
            }
            for (key, tiles) in regions {
                let region = Region::build(config, key);
                let mut replay =
                    Replay::from((config, &region, &terrain.palette));
                for origin in tiles {
                    self.tile(&mut replay, origin, blocks);
                }
            }
            self.totals.finish(std::mem::take(&mut self.bodies));
            self
        }

        /// Count final surface writes independently of whether a column has an ore candidate.
        fn surface(
            &mut self,
            replay: &Replay<'_>,
            column: &Column,
            feet: IVec3,
            id: BlockId,
        ) {
            let layers = column.layers.as_ref().unwrap();
            self.provinces.entry(layers.rocks).or_insert(feet);
            let raw = column.raw_top.max(ChunkPos::MIN_Y * Chunk::SIZE);
            let local = layers.rock_at(raw);
            let evidence = self.pebbles.entry(local).or_default();
            let config = replay.config;
            let rules = &config.geology.as_ref().unwrap().indicators;
            let p = I64Vec2::new(feet.x.into(), feet.z.into());
            let dry = column.surface.terrain.water.is_none();
            let rolled = dry
                && column.feature == BlockId::AIR
                && hash(config.seed, p, 806)
                    .is_multiple_of(u64::from(rules.loose_one_in));
            evidence.dry += usize::from(dry);
            evidence.rolls += usize::from(rolled);
            if id == BlockId::AIR {
                return;
            }
            if let Some(rock) =
                Rock::ALL.into_iter().find(|&r| replay.ids[r].loose == id)
            {
                assert_eq!(rock, local, "pebble at {feet}");
                assert!(rolled, "invalid pebble roll at {feet}");
                evidence.placed.get_or_insert((0, feet)).0 += 1;
            } else if let Some((ore, _)) = config
                .ores
                .iter()
                .zip(&replay.ids.ores)
                .find(|(_, d)| d.nugget == Some(id))
            {
                *self.nuggets.entry(ore.salt).or_default() += 1;
            }
        }

        /// Record one owned winner and flag the deepest local example for slice verification.
        fn record(
            &mut self,
            replay: &Replay<'_>,
            vein: &Vein,
            column: &Column,
            cell: IVec3,
        ) -> bool {
            let Some(body) = self.bodies.get_mut(&vein.key) else {
                // Outside winners still count for the slice comparison, never for this window.
                return false;
            };
            body.push(cell);
            let key = (vein.key.0, vein.key.3);
            let layers = column.layers.as_ref().unwrap();
            let host = layers.rock_at(cell.y);
            let stats = self.totals.windows.entry(key).or_default();
            *stats.hosts.entry(host).or_default() += 1;
            let ground = column.surface.terrain.ground;
            let depth = ground - cell.y;
            if self
                .examples
                .get(&key)
                .is_some_and(|(best, _)| *best >= depth)
            {
                return false;
            }
            let center = vein.center;
            let g = replay.region.sample(replay.config, center).0.ground;
            let example = format!(
                "key={:?} center=[{}, {}, {}] Gc={g} Sc={} window={:?} cell={cell} host={} G={ground} S={} cuts={:?} sequence={:?}",
                vein.key,
                center.x,
                vein.y,
                center.y,
                vein.smooth,
                vein.window,
                host.key(),
                layers.smooth,
                layers.cuts,
                layers.rocks
            );
            self.examples.insert(key, (depth, example));
            true
        }

        /// Register all selected centers before checking any vertically clipped spans.
        fn tile(
            &mut self,
            replay: &mut Replay<'_>,
            origin: I64Vec2,
            blocks: &BlockRegistry,
        ) {
            let config = replay.config;
            let ids = replay.ids;
            let upper = origin + I64Vec2::splat(i64::from(Chunk::SIZE - 1));
            let all = replay.intersecting(origin, upper, false);
            let ground = self.owns(origin)
                && (!self.wanted.provinces.is_empty()
                    || !self.wanted.pebbles.is_empty());
            let mut needed = ground;
            for vein in &all {
                if self.owns(vein.center)
                    && self.wanted.windows.contains(&(vein.key.0, vein.key.3))
                {
                    self.bodies.entry(vein.key).or_default();
                    needed = true;
                }
            }
            if !needed {
                return;
            }
            // Keep the full ordered list so outside and nonmetal veins can win against an owned vein.
            let tile = Tile::build(config, replay.region, ids, origin);
            let mut surface = BTreeMap::new();
            let mut check = SliceCheck::default();
            let mut verify = hash(config.seed, origin, 0).is_multiple_of(128);
            for i in 0..BiomeTile::CELLS {
                let side = Chunk::SIZE as usize;
                let p =
                    origin + I64Vec2::new((i % side) as i64, (i / side) as i64);
                let column =
                    replay.column_with(p, tile.at(p.x as i32, p.y as i32));
                let feet = IVec3::new(
                    p.x as i32,
                    column.surface.terrain.ground + 1,
                    p.y as i32,
                );
                if ground {
                    let (pos, local) = ChunkPos::from_world(feet);
                    let chunk = surface.entry(pos.0.y).or_insert_with(|| {
                        tile.slice(pos.origin().y, ids, config.dirt_depth)
                    });
                    self.surface(replay, &column, feet, chunk.get(local));
                }
                for (vein, cell) in check.winners(p, &column, &all, blocks) {
                    verify |= self.record(replay, vein, &column, cell);
                }
            }
            if verify {
                let (slices, cells) = check.compare(&tile, replay, blocks);
                self.checks.0 += slices;
                self.checks.1 += cells;
            }
        }
    }

    /// Expected full slices include all winners, even when their centers belong to another band.
    #[derive(Default)]
    struct SliceCheck(BTreeMap<i32, Vec<(LocalPos, BlockId)>>);

    impl SliceCheck {
        /// Scan complete spans independently of the production layer masks and column index.
        fn winners<'a>(
            &mut self,
            p: I64Vec2,
            column: &Column,
            contenders: &'a [Vein],
            blocks: &BlockRegistry,
        ) -> impl Iterator<Item = (&'a Vein, IVec3)> {
            let layers = column.layers.as_ref().unwrap();
            let spans = contenders.iter().flat_map(move |vein| {
                vein.span(p, layers.smooth)
                    .into_iter()
                    .flatten()
                    .map(move |y| (vein, y))
            });
            spans.filter_map(move |(vein, y)| {
                let (winner, id) = column.winner(p, y, contenders)?;
                // A shared Y may occur in several spans. Only its actual winner may emit it.
                if winner != vein.key {
                    return None;
                }
                assert_eq!(
                    blocks.property(id, "host"),
                    Some(layers.rock_at(y).key())
                );
                let cell = IVec3::new(p.x as i32, y, p.y as i32);
                let (pos, local) = ChunkPos::from_world(cell);
                self.0.entry(pos.origin().y).or_default().push((local, id));
                Some((vein, cell))
            })
        }

        /// Exact positions and state IDs plus an independent count exclude missing and extra ore.
        fn compare(
            self,
            tile: &Tile,
            replay: &Replay<'_>,
            blocks: &BlockRegistry,
        ) -> (usize, usize) {
            let slices = self.0.len();
            let mut cells = 0;
            for (y, winners) in self.0 {
                let slice = tile.slice(y, replay.ids, replay.config.dirt_depth);
                let mut count = 0;
                slice.for_each_matching(
                    |id| blocks.property(id, "host").is_some(),
                    |_, _| count += 1,
                );
                assert_eq!(count, winners.len(), "slice at y={y}");
                for (local, state) in winners {
                    assert_eq!(
                        slice.get(local),
                        state,
                        "slice at y={y} local={local:?}"
                    );
                }
                cells += count;
            }
            (slices, cells)
        }
    }

    impl Missing {
        /// Print fixed-window evidence for every seed and retain supplemental locations separately.
        fn review(&mut self, world: &Census, seed: i32) {
            let label = format!(
                "seed={seed} band={}..{}",
                world.band.start, world.band.end
            );
            let fixed = world.band.start == 0;
            for (key, (_, sample)) in &world.examples {
                if self.windows.remove(key) || fixed {
                    println!("{label} witness {sample}");
                }
            }
            for (sequence, p) in &world.provinces {
                if self.provinces.remove(sequence) || fixed {
                    println!("{label} province={sequence:?} at={p}");
                }
            }
            for rock in Rock::ALL {
                let empty = Pebbles::default();
                let stats = world.pebbles.get(&rock).unwrap_or(&empty);
                let (count, point) = match stats.placed {
                    Some((n, p)) => (n, p.to_string()),
                    None => (0, "无样本".to_owned()),
                };
                if (count > 0 && self.pebbles.remove(&rock)) || fixed {
                    println!(
                        "{label} pebble={} count={count} first={point} dry={} bare_rolls={}",
                        rock.key(),
                        stats.dry,
                        stats.rolls
                    );
                }
            }
            let (slices, cells) = world.checks;
            if fixed || !world.examples.is_empty() {
                assert!(slices > 0 && cells > 0);
            }
            // A targeted ore-only ring never measures surface clues.
            let landed = if world.provinces.is_empty() {
                "skipped".to_owned()
            } else {
                format!("{:?}", world.nuggets)
            };
            println!(
                "{label} verified_slices={slices} verified_cells={cells} landed={landed}"
            );
        }
    }

    /// Compare an entire bottom-layer window to unindexed point queries on both sides of its rim.
    #[test]
    fn census_keeps_empty_draws_and_outside_competition() {
        let (rules, mut config) = pack();
        let blocks = rules.blocks.0.as_ref();
        config.height_spline = vec![[0., -3.]];
        config.mountain_frequency = 0.;
        config.detail_frequency = 0.;
        config.tree_chance = 0.;
        config.cave_threshold = 0.;
        config.ruins = None;
        config.geology.as_mut().unwrap().basin = [[Rock::Limestone; 3]; 3];
        config.ores.retain(|o| matches!(o.salt, 1311 | 1312 | 1319));
        // The flat surface at sea - 3 puts this depth exactly on the world floor.
        let floor_y = ChunkPos::MIN_Y * Chunk::SIZE;
        let depth = config.sea_level.unwrap() - 3 - floor_y;
        for ore in &mut config.ores {
            // Lignite lies entirely below the floor. Coal and salt compete on its last valid row.
            let w = &mut ore.windows[0];
            w.min_depth = if ore.salt == 1311 { depth + 1 } else { depth };
            w.max_depth = w.min_depth;
            w.thickness = Some(1);
            w.rarity = 1;
            w.density = 1.;
        }
        let census = Census::builder()
            .band(0..32)
            .wanted(Missing::from(&config))
            .build()
            .scan(config.clone(), blocks);
        let ids = Palette::try_from((&config, blocks)).unwrap();
        let mut expected = BTreeMap::<VeinKey, usize>::new();
        let mut rim = 0;
        let mut lost = 0;
        // Ownership follows the four by four origin cells even on the negative boundary.
        let owned =
            |k: VeinKey| (-2..2).contains(&k.1) && (-2..2).contains(&k.2);
        for (x, z) in [(-64, -64), (-64, 0), (0, -64), (0, 0)] {
            let region = Region::build(&config, Region::key(x, z));
            let mut replay = Replay::from((&config, &region, &ids));
            let lo = I64Vec2::new(x.into(), z.into());
            let all = replay.intersecting(lo, lo + I64Vec2::splat(63), false);
            for z in lo.y..lo.y + 64 {
                for x in lo.x..lo.x + 64 {
                    let p = I64Vec2::new(x, z);
                    let column = replay.column(p);
                    if let Some((key, _)) = column.winner(p, floor_y, &all) {
                        if owned(key) {
                            *expected.entry(key).or_default() += 1;
                            rim += usize::from(
                                !(-32..32).contains(&x)
                                    || !(-32..32).contains(&z),
                            );
                        } else if column
                            .winner(
                                p,
                                floor_y,
                                all.iter().filter(|v| owned(v.key)),
                            )
                            .is_some()
                        {
                            lost += 1;
                        }
                    }
                }
            }
        }
        assert!(rim > 0 && lost > 0);
        assert_eq!(
            census.totals.windows[&(1311, WindowKey::Normal)].sizes,
            [0; 16]
        );
        for salt in [1311, 1312, 1319] {
            let mut actual = census.totals.windows[&(salt, WindowKey::Normal)]
                .sizes
                .clone();
            let mut counts: Vec<_> = expected
                .iter()
                .filter_map(|(k, &n)| (k.0 == salt).then_some(n))
                .collect();
            counts.resize(16, 0);
            counts.sort_unstable();
            actual.sort_unstable();
            assert_eq!(actual, counts, "salt={salt}");
        }
        println!("bottom rim={rim} lost_to_outside={lost}");
    }

    /// Collect full-key winners in each seed and reject minerals with no natural instance.
    #[test]
    #[ignore = "release census of all veins centered in eight 2048 by 2048 windows"]
    fn vein_distribution() {
        let (rules, config) = pack();
        let blocks = rules.blocks.0.as_ref();
        let seeds = [
            i32::MIN,
            -1_980_697_397,
            -1,
            0,
            1,
            20_261_128,
            123_456_789,
            i32::MAX,
        ];
        let mut missing = Missing::from(&config);
        let mut total = Totals::default();
        let mut zero = BTreeMap::from([
            (Rock::Slate, Vec::new()),
            (Rock::Granite, Vec::new()),
        ]);
        let mut inner = 0;
        for outer in (1024..=4096).step_by(REGION as usize) {
            // Run seeds independently and emit results in fixture order, never completion order.
            let worlds = std::thread::scope(|scope| {
                seeds
                    .map(|seed| {
                        let mut config = config.clone();
                        config.seed = seed;
                        let census = Census::builder()
                            .band(inner..outer)
                            .wanted(missing.clone())
                            .build();
                        scope.spawn(move || census.scan(config, blocks))
                    })
                    .map(|task| task.join().unwrap())
            });
            for (seed, mut world) in seeds.into_iter().zip(worlds) {
                missing.review(&world, seed);
                // Never merge supplemental bodies or per-seed pebble zeros into the fixed window.
                if inner != 0 {
                    for ((salt, key), stats) in &mut world.totals.windows {
                        stats.report(&format!("supplement seed={seed} band={inner}..{outer} salt={salt} {key}"));
                    }
                    continue;
                }
                for (rock, absent) in &mut zero {
                    if world
                        .pebbles
                        .get(rock)
                        .is_none_or(|stats| stats.placed.is_none())
                    {
                        absent.push(seed);
                    }
                }
                world
                    .totals
                    .report(&config, &format!("seed={seed} band=0..1024"));
                total.merge(world.totals);
            }
            if inner == 0 {
                total.report(&config, "all");
                println!(
                    "zero_slate={:?} zero_granite={:?}",
                    zero[&Rock::Slate],
                    zero[&Rock::Granite]
                );
            }
            println!(
                "radius={outer} missing_windows={:?} missing_provinces={:?} missing_pebbles={:?}",
                missing.windows, missing.provinces, missing.pebbles
            );
            if missing.windows.is_empty()
                && missing.provinces.is_empty()
                && missing.pebbles.is_empty()
            {
                break;
            }
            inner = outer;
        }
        assert_eq!(config.ores.len(), 22);
        assert!(
            missing.windows.is_empty(),
            "no natural winners for {:?}",
            missing.windows
        );
        assert!(missing.pebbles.is_empty() && missing.provinces.is_empty());
    }
}
