//! Cached horizontal columns and direct materialization of requested 32³ slices.
use super::{
    SITE_SPACING,
    ecology::Cave,
    erosion::Region,
    geology::Layers,
    groundcover::Indicators,
    palette::Palette,
    profile::Cover,
    ruins::{Survey, Write},
    surface::{LandSites, Surface},
    trees::{Hanging, Tree},
    veins::{Replay, Vein, VeinIndex, VeinKey},
};
use crate::WorldgenConfig;
use glam::{I64Vec2, IVec3};
use std::{
    borrow::Cow,
    ops::Range,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicUsize, Ordering},
    },
};
use typed_builder::TypedBuilder;
use voxel_block::BlockId;
use voxel_chunk::{Biome, BiomeTile};
use voxel_chunk::{Chunk, ChunkPos, LocalPos, SkyScan};

const _: () = assert!(SkyScan::LAYERS <= u128::BITS as usize);
const _: () = assert!(Chunk::SIZE as i64 % SITE_SPACING == 0);

/// Store only the winning local indices and states, never an entire generated chunk.
type OreCell = (u16, BlockId);
const _: () = assert!(Chunk::VOLUME <= u16::MAX as usize);
// The drawing planes store only playable heights and the exclusive world ceiling.
const _: () = assert!(ChunkPos::MIN_Y * Chunk::SIZE >= i16::MIN as i32);
const _: () = assert!(ChunkPos::MAX_Y * Chunk::SIZE <= i16::MAX as i32);

/// Keep each layer decision beside its surface so slicing never resamples a province.
#[derive(TypedBuilder)]
pub(super) struct Column {
    pub(super) surface: Surface,
    /// Preserve buried rock below the world floor without clamping it into the cover.
    pub(super) raw_top: i32,
    #[builder(default)]
    pub(super) layers: Option<Layers>,
    // Share the original samples with ruin clearance instead of probing the tile twice.
    pub(super) feature: BlockId,
    // Slices and point queries must agree on the exact merged openings.
    caves: [Option<Cave>; 3],
}

/// Transpose one stratum into the chunk's horizontal order for contiguous plane writes.
struct RockLayer {
    states: [BlockId; BiomeTile::CELLS],
    ends: [i16; BiomeTile::CELLS],
    // Only this half-open interval has columns on both sides of the upper interface.
    edge: Range<i32>,
}

impl RockLayer {
    /// Bind all three beds in one allocation, preserving the unclipped column
    /// data for point queries even where canyons or the world floor truncate a bed.
    #[expect(
        clippy::indexing_slicing,
        reason = "There is exactly one material and end per column in each bed."
    )]
    fn compile(columns: &[Column], ids: &Palette) -> Box<[Self; 3]> {
        let mut beds = Box::new(std::array::from_fn(|_| Self {
            states: [BlockId::AIR; BiomeTile::CELLS],
            ends: [0; BiomeTile::CELLS],
            edge: Range {
                start: i32::MAX,
                end: i32::MIN,
            },
        }));
        for (index, column) in columns.iter().enumerate() {
            let raw_end = column.raw_top + 1;
            let (ends, states) = match column.layers {
                Some(layers) => {
                    let [upper, lower] =
                        layers.cuts.map(|cut| raw_end.min(cut + 1));
                    ([raw_end, upper, lower], layers.rocks.map(|r| ids[r].raw))
                },
                None => ([raw_end; 3], [ids.rock; 3]),
            };
            for ((bed, end), state) in beds.iter_mut().zip(ends).zip(states) {
                let end = end.max(ChunkPos::MIN_Y * Chunk::SIZE);
                bed.states[index] = state;
                bed.ends[index] = end as i16;
                bed.edge.start = bed.edge.start.min(end);
                bed.edge.end = bed.edge.end.max(end);
            }
        }
        beds
    }

    /// A complete plane can still cross a province boundary and mix rock types.
    fn uniform(&self) -> Option<BlockId> {
        let [first, ..] = self.states;
        self.states.iter().all(|&id| id == first).then_some(first)
    }

    /// Copy complete planes directly, comparing heights only along a varying interface.
    #[expect(
        clippy::indexing_slicing,
        reason = "The requested planes are clipped to the slice and each plane has exactly 1024 cells."
    )]
    fn draw(&self, y: i32, lower: i32, cells: &mut [BlockId; Chunk::VOLUME]) {
        let start = lower.max(y);
        let end = self.edge.end.min(y + Chunk::SIZE);
        if start >= end {
            return;
        }
        let full = self.edge.start.clamp(start, end);
        let planes = cells.as_chunks_mut::<{ BiomeTile::CELLS }>().0;
        let plane = |h: i32| (h - y).cast_unsigned() as usize;
        for row in &mut planes[plane(start)..plane(full)] {
            row.copy_from_slice(&self.states);
        }
        for h in full..end {
            let row = &mut planes[plane(h)];
            for (i, cell) in row.iter_mut().enumerate() {
                if (h as i16) < self.ends[i] {
                    *cell = self.states[i];
                }
            }
        }
    }
}

/// Winning ore writes of one aligned slice, in survey order.
type OreLayer = Box<[OreCell]>;

/// Resolved ore one tile may retain: one dense slice's worth of bytes, shared
/// first-come by its marked layers. Very dense custom packs can exceed it
/// without retaining megabytes per tile or dropping a single winning cell.
const ORE_BUDGET: usize = size_of::<[BlockId; Chunk::VOLUME]>();

/// Store surface samples once rather than allocating all 32 vertical layers up front.
#[derive(TypedBuilder)]
pub(super) struct Tile {
    // Both local indexing and density draws refer to the same world-space corner.
    origin: I64Vec2,
    columns: Box<[Column]>,
    // Reuse the same three material planes across all vertical requests.
    rock: Box<[RockLayer; 3]>,
    veins: VeinIndex,
    // One lazy slot per set bit, including layers whose candidates all miss.
    // `None` marks a layer that did not fit the tile budget and is resolved per request.
    ore: Box<[OnceLock<Option<OreLayer>>]>,
    // Bytes of resolved ore this tile may still retain, shared by all its layers.
    #[builder(default = AtomicUsize::new(ORE_BUDGET))]
    ore_budget: AtomicUsize,
    pub(super) biomes: Arc<BiomeTile>,
    trees: Vec<Tree>,
    /// Resolve sparse canopy columns once, including supports above a slice boundary.
    hangings: Vec<Hanging>,
    /// Absolute heights keep a crossing wall independent of vertical load order.
    ruins: Box<[Write]>,
    /// Keep only the final destinations. All ranks, outside columns and site masks are temporary.
    indicators: Box<[Write]>,
    /// Exclusive top and state of the common basement, absent across unlike provinces.
    #[builder(default)]
    basement: Option<(i32, BlockId)>,
    cave_layers: u128,
    top: i32,
}

impl Tile {
    /// Sample the column footprint in world coordinates, then compute conservative layer limits.
    #[expect(
        clippy::indexing_slicing,
        reason = "The tile contains exactly one biome ID per column."
    )]
    pub(super) fn build(
        config: &WorldgenConfig,
        region: &Region,
        ids: &Palette,
        origin: I64Vec2,
    ) -> Self {
        let mut top = i32::MIN;
        let mut cave_layers = 0_u128;
        // A column carries a biome ID only. Every renderer reads the same palette.
        let mut biomes = BiomeTile {
            cells: [Biome::Plains; BiomeTile::CELLS],
        };
        // Each 32x32 tile touches only a 5x5 lattice of land sites. Cache the
        // classifications on the stack; no neighbor loads or global locks are needed.
        const SIDE: usize = Chunk::SIZE as usize / SITE_SPACING as usize + 1;
        let mut sites = LandSites::<SIDE>::new(origin);
        // One operation owns the temporary province cache and all off-tile probes.
        let mut replay = Replay::from((config, region, ids));
        let columns: Box<[Column]> = (0..BiomeTile::CELLS)
            .map(|index| {
                let side = Chunk::SIZE as usize;
                let x = index % side;
                let z = index / side;
                let p = origin + I64Vec2::new(x as i64, z as i64);
                let surface =
                    region.surface_with(config, p, |anchor| sites.slot(anchor));
                biomes.cells[index] = surface.biome;
                let column = replay.column_with(p, surface);
                let ground = surface.terrain.ground;
                // Dry columns reserve one extra cell for their ground cover.
                top = top.max(surface.terrain.top().max(ground + 1));
                for c in column.caves.iter().flatten() {
                    // A vertical stack may contain hundreds of solid blocks between a
                    // high mountain and its tunnels. Mark only slices that intersect a cave.
                    for layer in (c.floor + 1).div_euclid(Chunk::SIZE)
                        ..=(c.roof - 1).div_euclid(Chunk::SIZE)
                    {
                        cave_layers |= 1_u128 << (layer - ChunkPos::MIN_Y);
                    }
                }
                column
            })
            .collect();
        // Keep the drawing planes under the same eviction policy as the columns.
        let rock = RockLayer::compile(&columns, ids);
        let base = &rock[2];
        let basement = base.uniform().map(|state| (base.edge.start, state));
        let (trees, anchors) = Tree::grove(config, region, origin);
        let hangings = anchors
            .into_iter()
            .filter_map(|anchor| anchor.resolve(&trees, &columns, ids))
            .collect();
        for tree in &trees {
            top = top.max(tree.top());
        }
        // Count only this tile's highest write so empty upper slices can still return early.
        let (ruins, footprint) =
            Survey::new(config, region, ids, origin, &columns)
                .map(|survey| survey.writes())
                .unwrap_or_default();
        if let Some(last) = ruins.last() {
            top = top.max(last.y);
        }
        // Survey the unmodified substrate before indexing this tile's ore bodies.
        let hi = origin + I64Vec2::splat(i64::from(Chunk::SIZE - 1));
        let veins =
            VeinIndex::new(origin, replay.intersecting(origin, hi, false));
        // Resolve clues after site clearance, even when only a neighboring tile contains ore.
        let indicators = Indicators::builder()
            .replay(&mut replay)
            .origin(origin)
            .columns(&columns)
            .veins(&veins)
            .footprint(&footprint)
            .build()
            .collect();
        Self::builder()
            .origin(origin)
            .columns(columns)
            .ore(
                (0..veins.layers.count_ones())
                    .map(|_| OnceLock::new())
                    .collect(),
            )
            .veins(veins)
            .biomes(Arc::new(biomes))
            .trees(trees)
            .hangings(hangings)
            .ruins(ruins)
            .indicators(indicators)
            .rock(rock)
            .basement(basement)
            .cave_layers(cave_layers)
            .top(top)
            .build()
    }

    /// The interior surface is the same one used for spawn and ecology queries.
    pub(super) fn at(&self, x: i32, z: i32) -> Surface {
        let index = (x.rem_euclid(Chunk::SIZE)
            + Chunk::SIZE * z.rem_euclid(Chunk::SIZE))
        .cast_unsigned() as usize;
        self.columns.get(index).expect("tile index").surface
    }

    /// Skip homogeneous layers and allocate overlays only for actual aquatic plants.
    #[expect(
        clippy::indexing_slicing,
        reason = "Each layer has exactly 1024 columns and lies within the requested 32-cell span."
    )]
    pub(super) fn slice(&self, y: i32, ids: &Palette, depth: i32) -> Chunk {
        if y > self.top {
            return Chunk::Uniform(BlockId::AIR);
        }
        let end = y + Chunk::SIZE;
        // An unaligned slice can straddle two mask bits, including across Y=0.
        let layer =
            |h: i32| ChunkPos(IVec3::Y * h.div_euclid(Chunk::SIZE)).layer_bit();
        let mask = layer(y) | layer(end - 1);
        // Winners depend only on the immutable natural column. An empty result
        // also lets a false-positive vein box take the uniform-rock path.
        let ore = self.ore_cells(y, mask);
        let has_caves = self.cave_layers & mask != 0;
        let [upper, middle, base] = self.rock.as_ref();
        let has_cover = end > upper.edge.start;
        if !has_cover && !has_caves && ore.is_empty() {
            // The basement is the common case. In shallower rock a slice
            // must be wholly between the two extreme interfaces to skip drawing.
            if let Some((limit, rock)) = self.basement
                && end <= limit
            {
                return Chunk::Uniform(rock);
            }
            for [bed, below] in self.rock.array_windows() {
                if y >= below.edge.end
                    && end <= bed.edge.start
                    && let Some(rock) = bed.uniform()
                {
                    return Chunk::Uniform(rock);
                }
            }
        }
        let mut cells = Box::new([BlockId::AIR; Chunk::VOLUME]);
        // Each deeper bed overwrites the one above it up to its exact local
        // interface. No shallower bed needs to start below that interface's minimum.
        upper.draw(y, middle.edge.start, &mut cells);
        middle.draw(y, base.edge.start, &mut cells);
        base.draw(y, y, &mut cells);
        // Underground slices need neither surface samples nor water overlays.
        let overlays = if has_cover {
            self.draw_cover(y, ids, depth, &mut cells)
        } else {
            Vec::new()
        };
        if has_caves {
            for (index, column) in self.columns.iter().enumerate() {
                // Clip the merged tunnels to this vertical slice. Only an actual
                // passage floor may hold a feature, even if the roof crosses a chunk.
                for cave in column.caves.iter().flatten() {
                    for h in (cave.floor + 1).max(y)..cave.roof.min(end) {
                        let i = index
                            + BiomeTile::CELLS
                                * (h - y).cast_unsigned() as usize;
                        cells[i] = if h == cave.floor + 1 {
                            cave.feature
                        } else {
                            BlockId::AIR
                        };
                    }
                }
            }
        }
        // Even the bulk-filled prefix can contain ore. Carved passages and
        // mushrooms already occupy their cells, and structures still draw last.
        for &(slot, state) in ore.iter() {
            cells[usize::from(slot)] = state;
        }
        for tree in &self.trees {
            tree.draw(y, ids, &self.columns, &mut *cells);
        }
        // All overlapping crowns take precedence over a hanging decoration.
        for hanging in &self.hangings {
            hanging.draw(y, &mut *cells);
        }
        // Most tiles have no ruins. Keep the larger layouts' sparse pass off the hot path.
        if !self.ruins.is_empty() {
            self.draw_ruins(y, &mut cells);
        }
        // Trunks, canopies, hanging decorations and masonry all keep their cells.
        if !self.indicators.is_empty() {
            self.draw_indicators(y, &mut cells);
        }
        Chunk::from(cells).with_overlays(overlays.into_iter().collect())
    }

    /// Paint the cover and water only where they can intersect this slice.
    #[expect(
        clippy::indexing_slicing,
        reason = "Each column and height is clipped to the requested volume."
    )]
    fn draw_cover(
        &self,
        y: i32,
        ids: &Palette,
        depth: i32,
        cells: &mut [BlockId; Chunk::VOLUME],
    ) -> Vec<(LocalPos, BlockId)> {
        let end = y + Chunk::SIZE;
        let mut overlays = Vec::new();
        for (index, column) in self.columns.iter().enumerate() {
            let terrain = column.surface.terrain;
            // Raw rock is complete, including the varying surface interface.
            let raw_end = (column.raw_top + 1).max(y);
            let top = terrain.top().max(terrain.ground + 1);
            for h in raw_end..=top.min(end - 1) {
                let i =
                    index + BiomeTile::CELLS * (h - y).cast_unsigned() as usize;
                cells[i] = column.at(h, ids, depth);
            }
            // There is at most one submerged decoration in this horizontal column.
            let base = terrain.ground + 1 - y;
            if terrain.water.is_some()
                && (0..Chunk::SIZE).contains(&base)
                && column.feature != BlockId::AIR
            {
                let slot =
                    index + BiomeTile::CELLS * base.cast_unsigned() as usize;
                overlays.push((
                    LocalPos::from_index(slot).expect("bounded water cell"),
                    column.feature,
                ));
            }
        }
        overlays
    }

    /// Clip sparse clues by absolute height and recheck occupancy after every other pass.
    #[expect(
        clippy::indexing_slicing,
        reason = "The collector clips all destinations to this tile and the loop clips Y."
    )]
    fn draw_indicators(&self, y: i32, cells: &mut [BlockId; Chunk::VOLUME]) {
        let first = self.indicators.partition_point(|w| w.y < y);
        for write in self.indicators[first..]
            .iter()
            .take_while(|w| w.y < y + Chunk::SIZE)
        {
            let column = usize::from(write.column);
            let slot = column
                + BiomeTile::CELLS * (write.y - y).cast_unsigned() as usize;
            // Only nuggets can be collected over a nonempty feature, and only
            // over a dry plant. A later crown or hanging cannot inherit that permission.
            if cells[slot] == BlockId::AIR
                || cells[slot] == self.columns[column].feature
            {
                cells[slot] = write.state;
            }
        }
    }

    /// Reuse resolved ore at aligned heights. Offset slices must keep their own local indices.
    fn ore_cells(&self, y: i32, mask: u128) -> Cow<'_, [OreCell]> {
        if self.veins.layers & mask == 0 {
            return Cow::Borrowed(&[]);
        }
        // Count lower set bits to address a compact slot even for negative world heights.
        let slot = (y.rem_euclid(Chunk::SIZE) == 0).then(|| {
            let rank = (self.veins.layers & (mask - 1)).count_ones();
            self.ore.get(rank as usize).expect("marked ore layer")
        });
        let Some(slot) = slot else {
            return Cow::Owned(self.resolve_ore(y));
        };
        // Resolve inside the initializer so concurrent first requests wait for
        // one survey instead of repeating it.
        let mut uncached = None;
        let cached = slot.get_or_init(|| {
            let writes = self.resolve_ore(y);
            let bytes = writes.len() * size_of::<OreCell>();
            let reserved = self
                .ore_budget
                .try_update(Ordering::Relaxed, Ordering::Relaxed, |left| {
                    left.checked_sub(bytes)
                })
                .is_ok();
            if reserved {
                Some(writes.into_boxed_slice())
            } else {
                uncached = Some(writes);
                None
            }
        });
        match (cached, uncached) {
            (Some(writes), _) => Cow::Borrowed(writes),
            (None, Some(writes)) => Cow::Owned(writes),
            (None, None) => Cow::Owned(self.resolve_ore(y)),
        }
    }

    /// Visit each intersecting body in priority order. Only an actual hit
    /// reserves a cell, so a rejected host or density draw never blocks a later vein.
    #[expect(
        clippy::indexing_slicing,
        reason = "Each bounding box is clipped to this tile before indexing the columns."
    )]
    fn resolve_ore(&self, y: i32) -> Vec<OreCell> {
        const _: () = assert!(Chunk::SIZE == u32::BITS as i32);
        let mut occupied = [0_u32; BiomeTile::CELLS];
        let mut writes = Vec::new();
        let top = y + Chunk::SIZE - 1;
        for (index, p, vein) in self.veins.columns_in_slice(self.origin, y) {
            let column = &self.columns[index];
            let layers = column.layers.as_ref().expect("ore requires layers");
            let ceiling = top.min(column.raw_top);
            if !vein.can_replace(layers, y..=ceiling) {
                continue;
            }
            let Some(span) = vein.span(p, layers.smooth) else {
                continue;
            };
            let first = y.max(*span.start());
            let end = ceiling.min(*span.end());
            for h in first..=end {
                let dy = (h - y).cast_unsigned();
                let bit = 1_u32 << dy;
                // Reuse the point-query rules against untouched host rock, just
                // for the single contender whose box and height we already clipped.
                if occupied[index] & bit == 0
                    && let Some((_, state)) = column.winner(p, h, [vein])
                {
                    occupied[index] |= bit;
                    writes.push((
                        (index + BiomeTile::CELLS * dy as usize) as u16,
                        state,
                    ));
                }
            }
        }
        writes
    }

    /// Apply only the absolute courses in this slice, after trees and their hangings.
    #[cold]
    #[expect(
        clippy::indexing_slicing,
        reason = "The survey clips each column and the sorted range bounds the layer."
    )]
    fn draw_ruins(&self, y: i32, cells: &mut [BlockId; Chunk::VOLUME]) {
        let first = self.ruins.partition_point(|write| write.y < y);
        for write in self.ruins[first..]
            .iter()
            .take_while(|write| write.y < y + Chunk::SIZE)
        {
            let column = usize::from(write.column);
            let i = column
                + BiomeTile::CELLS * (write.y - y).cast_unsigned() as usize;
            // A branch or hanging here means the full-site clearance proof failed.
            debug_assert!(
                cells[i] == BlockId::AIR
                    || cells[i] == self.columns[column].feature
            );
            cells[i] = write.state;
        }
    }
}

impl Column {
    /// Resolve a cell against its untouched natural host, never a previously written ore state.
    #[expect(
        clippy::indexing_slicing,
        reason = "Rock discriminants are exactly the nine deposit slots."
    )]
    pub(super) fn winner<'a>(
        &self,
        p: I64Vec2,
        y: i32,
        ordered: impl IntoIterator<Item = &'a Vein>,
    ) -> Option<(VeinKey, BlockId)> {
        let layers = self.layers.as_ref()?;
        let terrain = self.surface.terrain;
        // Thin soil over a dry potential foundation must still support a three-cell probe.
        if y > self.raw_top
            || y < ChunkPos::MIN_Y * Chunk::SIZE
            || (terrain.water.is_none()
                && y >= terrain.ground - 2
                && matches!(
                    self.surface.cover,
                    Cover::Meadow | Cover::Mud | Cover::Sand | Cover::Gravel
                ))
            || self
                .caves
                .iter()
                .flatten()
                .any(|c| c.floor < y && y < c.roof)
        {
            return None;
        }
        let rock = layers.rock_at(y);
        ordered.into_iter().find_map(|vein| {
            if !vein.window.contains(&y)
                || vein.mountain.is_some_and(|limit| terrain.ground < limit)
            {
                return None;
            }
            let state = vein.deposit.states[rock as usize]?;
            vein.hits(p, y, layers.smooth).then_some((vein.key, state))
        })
    }

    /// Select rock, soil, vegetation and water without baking any color into the cell.
    fn at(&self, y: i32, ids: &Palette, depth: i32) -> BlockId {
        let s = self.surface;
        let ground = s.terrain.ground;
        if y > ground {
            return if s.terrain.water.is_some() {
                ids.water
            } else {
                self.feature
            };
        }
        // Reuse the same layers that bounded the solid prefix and supported the site.
        s.substrate(y, ids, depth, self.layers.as_ref())
    }
}

impl Surface {
    /// Find the first natural rock below the actual cover, ignoring caves and ore.
    pub(super) fn raw_top(self, ids: &Palette, depth: i32) -> i32 {
        let ground = self.terrain.ground;
        match self.cover {
            Cover::Cliff => ground,
            Cover::RedRock => ground - ids.strata.len() as i32,
            _ => ground - (depth + self.profile.soil).max(0) - 1,
        }
    }

    /// Use the same top block and stratum selection for near and distant terrain.
    // The foundation check adds a call site. Keep the hot slice loop from
    // copying a whole Surface into a separate call for every rock voxel.
    #[inline]
    pub(super) fn substrate(
        self,
        y: i32,
        ids: &Palette,
        depth: i32,
        layers: Option<&Layers>,
    ) -> BlockId {
        let ground = self.terrain.ground;
        let raw_top = self.raw_top(ids, depth);
        // Never clamp actual rock placement to the world floor. Only gravel
        // looks up a representative rock for a buried, possibly unreachable cell.
        if y <= raw_top {
            return layers.map_or(ids.rock, |l| ids[l.rock_at(y)].raw);
        }
        match self.cover {
            Cover::Cliff => {
                unreachable!("bare cliffs end at the first raw block")
            },
            Cover::RedRock => {
                // Adjacent slopes keep the same bands at equal absolute heights.
                let band = y.rem_euclid(ids.strata.len() as i32) as usize;
                *ids.strata.get(band).expect("wrapped stratum index")
            },
            Cover::Gravel => {
                let y = raw_top.max(ChunkPos::MIN_Y * Chunk::SIZE);
                let rock =
                    layers.expect("gravel requires regional rocks").rock_at(y);
                ids[rock].gravel
            },
            Cover::Ice => ids.ice,
            Cover::Sand => ids.sand,
            Cover::Snow if y == ground => ids.snow,
            Cover::Meadow if y == ground => ids.grass,
            Cover::Snow | Cover::Meadow | Cover::Mud => ids.earth,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Rock, TerrainSurface,
        regional::{Terrain, geology::Stratigraphy, profile::BiomeProfile},
    };
    use std::{
        collections::{BTreeMap, BTreeSet},
        path::Path,
    };
    use voxel_assets::ContentRules;

    /// Bind the real pack but disable ore replacement and leave the terrain solid for rock checks.
    fn pack() -> (ContentRules, WorldgenConfig) {
        let rules = ContentRules::load_dir(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/content"),
        )
        .unwrap();
        let mut config: WorldgenConfig =
            serde_json::from_str(&rules.worldgen.0).unwrap();
        config.ores.clear();
        config.cave_threshold = 0.;
        (rules, config)
    }

    /// Keep the measured chunks and the independent source-to-nugget survey together.
    #[derive(serde::Deserialize)]
    struct Workload {
        seed: i32,
        chunks: Vec<[i32; 3]>,
        #[serde(default)]
        sources: Vec<[[i32; 3]; 2]>,
    }

    impl Workload {
        /// Require the expected request count and start each case with both caches empty.
        fn prepare<const N: usize>(
            &self,
            rules: &ContentRules,
        ) -> (Terrain, [ChunkPos; N]) {
            let mut config: WorldgenConfig =
                serde_json::from_str(&rules.worldgen.0).unwrap();
            config.seed = self.seed;
            let coords: [[i32; 3]; N] =
                self.chunks.as_slice().try_into().expect("workload size");
            let positions = coords.map(|xyz| ChunkPos(IVec3::from_array(xyz)));
            (Terrain::new(config, &rules.blocks.0).unwrap(), positions)
        }

        /// Match the two final slices to the survey before reading any buried source slices.
        fn verify_crossing(&self, rules: &ContentRules) {
            let (terrain, [west, east]) = self.prepare(rules);
            assert_eq!(west.0 + IVec3::X, east.0);
            let nugget = rules
                .blocks
                .0
                .state_by_name("ground_sphalerite_nugget")
                .unwrap();
            let mut targets = BTreeSet::new();
            let [hints_west, hints_east] = [west, east].map(|pos| {
                let (chunk, _) = terrain.census(pos);
                let before = targets.len();
                chunk.for_each_matching(
                    |id| id == nugget,
                    |local, _| {
                        targets.insert(
                            (pos.origin() + local.as_ivec3()).to_array(),
                        );
                    },
                );
                targets.len() - before
            });
            assert!(hints_west > 0 && hints_east > 0);
            assert_eq!(targets.len(), 12);
            println!("hints_west={hints_west} hints_east={hints_east}");
            self.verify_sources(&terrain, targets);
        }

        /// Trace each measured arrival to its highest winning source in the same body.
        fn verify_sources(
            &self,
            terrain: &Terrain,
            mut targets: BTreeSet<[i32; 3]>,
        ) {
            use crate::regional::field::hash;
            let body = (1305, -30, 0, crate::WindowKey::Normal);
            // Reconstruct the survey's row-major radius-three offsets independently.
            // Swapping two real sources of the same mineral must invalidate the fixture.
            let offsets: Vec<_> = (-3..=3)
                .flat_map(|z| (-3..=3).map(move |x| I64Vec2::new(x, z)))
                .filter(|d| (1..=9).contains(&d.length_squared()))
                .collect();
            let mut crossed = false;
            for &[source, target] in &self.sources {
                assert!(targets.remove(&target), "unexpected clue {target:?}");
                let [x, y, z] = source;
                let (src, local) =
                    ChunkPos::from_world(IVec3::from_array(source));
                crossed |= src.0.x != target[0].div_euclid(Chunk::SIZE);
                let tile = terrain.tile(src);
                let i = local.index() % BiomeTile::CELLS;
                let column = &tile.columns[i];
                let p = I64Vec2::new(x.into(), z.into());
                let vein = tile.veins.at(i).find(|v| v.key == body).unwrap();
                let roll = |k| hash(self.seed, p, vein.channel(k));
                assert!(roll(14).is_multiple_of(14));
                let bits = roll(16);
                let delta = if bits & 1 == 0 {
                    I64Vec2::ZERO
                } else {
                    offsets[((bits >> 1) % offsets.len() as u64) as usize]
                };
                assert_eq!(
                    p + delta,
                    I64Vec2::new(target[0].into(), target[2].into())
                );
                let ground = column.surface.terrain.ground;
                let depth = terrain
                    .config
                    .geology
                    .as_ref()
                    .expect("ore requires geology")
                    .indicators
                    .depth;
                let winner = (ground - depth..=ground).rev().find_map(|h| {
                    let (key, state) = column.winner(p, h, tile.veins.at(i))?;
                    (key == body).then_some((h, state))
                });
                assert_eq!(winner, Some((y, terrain.generate(src).get(local))));
            }
            assert!(targets.is_empty() && crossed);
        }
    }

    impl Terrain {
        /// Count potential ore passes from the resident index without instrumenting generation.
        fn census(&self, pos: ChunkPos) -> (Chunk, u128) {
            assert!(pos.in_world());
            let chunk = self.generate(pos);
            let tile = self.tiles.ready((pos.0.x, pos.0.z)).unwrap();
            let mask = tile.veins.layers;
            let visited = mask.count_ones();
            let skipped = (ChunkPos::MIN_Y..ChunkPos::MAX_Y)
                .filter(|&y| mask & ChunkPos(pos.0.with_y(y)).layer_bit() == 0)
                .count() as u32;
            let layers = (ChunkPos::MAX_Y - ChunkPos::MIN_Y) as u32;
            assert_eq!(skipped + visited, layers);
            println!(
                "seed={} chunk={} mask={mask:#x} skipped={skipped} visited={visited} skip={:.2}% peak_regions={} peak_tiles={}",
                self.config.seed,
                pos.0,
                100. * f64::from(skipped) / f64::from(layers),
                self.stats().peak_entries,
                self.tiles.stats().peak_entries
            );
            (chunk, mask)
        }
    }

    /// Reject stale benchmarks that time air, miss real ore or join clues from unrelated veins.
    /// A dense marked layer must still be retained once the tile budget is
    /// shared by bytes instead of split evenly across all marked layers.
    #[test]
    fn dense_ore_layer_is_cached() {
        let rules = ContentRules::load_dir(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/content"),
        )
        .unwrap();
        let mut config: WorldgenConfig =
            serde_json::from_str(&rules.worldgen.0).unwrap();
        config.seed = 20_261_128;
        let terrain = Terrain::new(config, &rules.blocks.0).unwrap();
        // TERRAIN_REVISION 14 resolves 2,343 ore cells in this layer.
        let pos = ChunkPos(IVec3::new(-3, 4, 1));
        terrain.census(pos);
        let tile = terrain.tile(pos);
        let mask = pos.layer_bit();
        assert_ne!(tile.veins.layers & mask, 0, "fixture lost its ore layer");
        let rank = (tile.veins.layers & (mask - 1)).count_ones() as usize;
        let fresh = tile.resolve_ore(pos.origin().y);
        // Even splitting retained at most 2,048 cells per layer for this tile.
        assert!(fresh.len() > 2_048, "fixture is no longer dense");
        let cached = tile.ore[rank].get().and_then(Option::as_deref);
        assert_eq!(cached, Some(fresh.as_slice()));
    }

    #[test]
    fn geology_workload_census() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/geology_workloads.json");
        let workloads: BTreeMap<String, Workload> = serde_json::from_slice(
            &std::fs::read(path).expect("geology workloads must be registered"),
        )
        .unwrap();
        assert_eq!(workloads.len(), 3);
        // Keep caves and all competing deposits enabled, just as in the benchmark.
        let rules = ContentRules::load_dir(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/content"),
        )
        .unwrap();
        let blocks = rules.blocks.0.as_ref();
        let origin = Terrain::new(
            serde_json::from_str(&rules.worldgen.0).unwrap(),
            blocks,
        )
        .unwrap();
        let height = origin.surface(0, 0).terrain.ground;
        println!("regional origin height={height}");
        origin.census(ChunkPos::from_world(IVec3::Y * height).0);

        let (terrain, [pos]) = workloads["empty_deep"].prepare(&rules);
        let (deep, empty_mask) = terrain.census(pos);
        let slice_bit = pos.layer_bit();
        assert_eq!(empty_mask & slice_bit, 0);
        assert_eq!(
            deep,
            Chunk::Uniform(blocks.state_by_name("granite_raw").unwrap())
        );

        let (terrain, [pos]) = workloads["real_ore"].prepare(&rules);
        let (chunk, mask) = terrain.census(pos);
        assert_ne!(mask & pos.layer_bit(), 0);
        let mut ore_cells = 0;
        chunk.for_each_matching(
            |id| blocks.property(id, "host").is_some(),
            |_, _| ore_cells += 1,
        );
        assert!(ore_cells > 0);
        println!("ore_cells={ore_cells}");
        // This exact cell was verified after moving sulfur to the normal window.
        let (witness, local) = ChunkPos::from_world(IVec3::new(-852, 256, 750));
        assert_eq!(witness, pos);
        assert_eq!(
            blocks.state_name(chunk.get(local)),
            "horizon:ore_sulfur[host=andesite]"
        );

        workloads["nuggets_cross_boundary"].verify_crossing(&rules);
    }

    /// Bare ridges, a cut-through beach and the bottom clamp must read the actual first raw cell.
    #[test]
    fn geology_cover_and_fallback() {
        let (rules, mut config) = pack();
        let blocks = rules.blocks.0.as_ref();
        let ids = Palette::try_from((&config, blocks)).unwrap();
        let layers = Layers {
            smooth: 330,
            cuts: [292, 232],
            rocks: [Rock::Basalt, Rock::Gneiss, Rock::Granite],
        };
        let surface = |ground, biome, cover| {
            Surface::builder()
                .terrain(TerrainSurface {
                    ground,
                    water: None,
                })
                .biome(biome)
                .profile(BiomeProfile::get(biome))
                .cover(cover)
                .temperature(0.3)
                .moisture(0.5)
                .bank(0.)
                .build()
        };
        let peak = surface(430, Biome::RockyMountain, Cover::Cliff);
        assert_eq!(peak.terrain.ground - 304, 126);
        assert_eq!(
            peak.substrate(304, &ids, 3, Some(&layers)),
            blocks.state_by_name("basalt_raw").unwrap()
        );
        let cliff = surface(232, Biome::RockyMountain, Cover::Cliff);
        assert_eq!(cliff.raw_top(&ids, 3), cliff.terrain.ground);
        assert_eq!(
            cliff.substrate(232, &ids, 3, Some(&layers)),
            blocks.state_by_name("granite_raw").unwrap()
        );
        let beach = surface(295, Biome::Beach, Cover::Gravel);
        assert_eq!(
            beach.raw_top(&ids, 3),
            beach.terrain.ground - 1 - (3 + beach.profile.soil).max(0)
        );
        for y in 291..=295 {
            assert_eq!(
                beach.substrate(y, &ids, 3, Some(&layers)),
                blocks.state_by_name("gneiss_gravel").unwrap()
            );
        }
        assert_eq!(
            beach.substrate(290, &ids, 3, Some(&layers)),
            blocks.state_by_name("gneiss_raw").unwrap()
        );
        let floor = surface(-128, Biome::Beach, Cover::Gravel);
        let buried = Layers {
            smooth: -110,
            cuts: [-130, -170],
            rocks: layers.rocks,
        };
        assert_eq!(floor.raw_top(&ids, 3), -133);
        assert_eq!(
            floor.substrate(-128, &ids, 3, Some(&buried)),
            blocks.state_by_name("basalt_gravel").unwrap()
        );
        assert_eq!(
            floor.substrate(-133, &ids, 3, Some(&buried)),
            blocks.state_by_name("gneiss_raw").unwrap()
        );
        let red = surface(340, Biome::RedCanyon, Cover::RedRock);
        let (band_count, period) =
            (config.blocks.strata.len(), ids.strata.len());
        assert_eq!((band_count, period), (18, 48));
        assert_eq!(red.raw_top(&ids, 3), 292);
        assert_eq!(
            red.substrate(292, &ids, 3, Some(&layers)),
            blocks.state_by_name("gneiss_raw").unwrap()
        );
        // A minimal pack needs only its old single rock and no province materials.
        config.geology = None;
        config.blocks.stone = "stone".parse().unwrap();
        let single = Palette::try_from((&config, blocks)).unwrap();
        assert!(single.rocks.is_none());
        assert_eq!(
            peak.substrate(304, &single, 3, None),
            blocks.state_by_name("stone").unwrap()
        );
    }

    /// Matching endpoints must not hide a thin different layer inside an all-rock slice.
    #[test]
    fn geology_solid_prefix_and_uniform_deep_layers() {
        let (rules, mut config) = pack();
        let blocks = rules.blocks.0.as_ref();
        // Keep the flat surface at S=136, with a waterline inside the 128 slice.
        config.sea_level = Some(139);
        config.height_spline = vec![[0., -3.]];
        config.mountain_frequency = 0.;
        config.detail_frequency = 0.;
        config.tree_chance = 0.;
        config.ruins = None;
        let geology = config.geology.as_mut().unwrap();
        geology.basin = [[Rock::Basalt, Rock::Slate, Rock::Basalt]; 3];
        geology.top_thickness = [28; 2];
        geology.middle_thickness = [2; 2];
        let ids = Palette::try_from((&config, blocks)).unwrap();
        let region = Region::build(&config, (0, 0));
        let tile = Tile::build(&config, &region, &ids, I64Vec2::ZERO);
        let basalt = blocks.state_by_name("basalt_raw").unwrap();
        let slate = blocks.state_by_name("slate_raw").unwrap();
        let slice = |y| tile.slice(y, &ids, config.dirt_depth);
        assert_eq!(
            slice(ChunkPos::MIN_Y * Chunk::SIZE),
            Chunk::Uniform(basalt)
        );
        assert_eq!(slice(160), Chunk::Uniform(BlockId::AIR));
        let mixed = slice(96);
        assert_eq!(mixed.uniform(), None);
        // S=136, cuts 108 and 106. Both slice endpoints are basalt.
        mixed.for_each_matching(
            |_| true,
            |local, state| {
                let y = 96 + local.as_ivec3().y;
                assert_eq!(
                    state,
                    if (107..=108).contains(&y) {
                        slate
                    } else {
                        basalt
                    }
                );
            },
        );
        // Force the surface to share its slice with a layer boundary and a waterline.
        config.geology.as_mut().unwrap().top_thickness = [6; 2];
        let tile = Tile::build(&config, &region, &ids, I64Vec2::ZERO);
        let surface = tile.slice(128, &ids, config.dirt_depth);
        for (index, col) in tile.columns.iter().enumerate() {
            assert_eq!(col.layers.unwrap().cuts, [130, 128]);
            for y in 128..=139 {
                let cell = LocalPos::from_index(
                    index
                        + BiomeTile::CELLS * usize::try_from(y - 128).unwrap(),
                )
                .unwrap();
                assert_eq!(
                    surface.get(cell),
                    col.at(y, &ids, config.dirt_depth)
                );
            }
        }
    }

    /// Compare all cells of real mixed-province slices against an unsegmented column lookup.
    #[test]
    fn geology_mixed_basements_and_caves_follow_each_column() {
        let (rules, mut config) = pack();
        config.tree_chance = 0.;
        config.ruins = None;
        config.mountain_frequency = 0.;
        config.biome_frequency = 0.03;
        config.height_spline = vec![[0., -3.]];
        let geology = config.geology.as_mut().unwrap();
        geology.province_size = 8;
        geology.site_jitter = 2;
        geology.border_warp = 1;
        geology.basin[0][2] = Rock::Sandstone;
        geology.basin[1][2] = Rock::Shale;
        let ids =
            Palette::try_from((&config, rules.blocks.0.as_ref())).unwrap();
        let region = Region::build(&config, (-1, -1));
        for (caves, common) in [(false, false), (true, false), (true, true)] {
            // Retain the same tunnels but give the last pass a bulk-fillable
            // basement. A cave must veto the uniform return even in that case.
            if common {
                for sequence in &mut config.geology.as_mut().unwrap().basin {
                    sequence[2] = Rock::Granite;
                }
            }
            config.cave_threshold = if caves { 1. } else { 0. };
            let tile = Tile::build(&config, &region, &ids, I64Vec2::splat(-32));
            let mut basement = std::collections::BTreeSet::new();
            let mut carved = 0;
            let mut carved_in_basement = 0;
            for y in (-128..128).step_by(Chunk::SIZE as usize) {
                let slice = tile.slice(y, &ids, config.dirt_depth);
                for (index, col) in tile.columns.iter().enumerate() {
                    for h in y..y + Chunk::SIZE {
                        let mut expected = col.at(h, &ids, config.dirt_depth);
                        if h == -128 {
                            basement.insert(expected);
                        }
                        for cave in col.caves.iter().flatten() {
                            if cave.floor < h && h < cave.roof {
                                expected = if h == cave.floor + 1 {
                                    cave.feature
                                } else {
                                    BlockId::AIR
                                };
                                carved += 1;
                                if tile.basement.is_some_and(|(end, _)| {
                                    y + Chunk::SIZE <= end
                                }) {
                                    carved_in_basement += 1;
                                }
                            }
                        }
                        let cell = LocalPos::from_index(
                            index
                                + BiomeTile::CELLS
                                    * usize::try_from(h - y).unwrap(),
                        )
                        .unwrap();
                        assert_eq!(
                            slice.get(cell),
                            expected,
                            "column {index}, y={h}"
                        );
                    }
                }
            }
            assert_eq!(basement.len() == 1, common);
            assert_eq!(carved > 0, caves);
            assert_eq!(carved_in_basement > 0, common);
        }
    }

    /// Independent, unclipped lapis field for the probability-one fixtures below.
    struct LapisField {
        clusters: Vec<(I64Vec2, [glam::Vec3; 3])>,
        size: i32,
        half: i32,
    }

    impl LapisField {
        /// Enumerate the whole 64x64 corner and an extra two origin cells on each side.
        fn around(seed: i32, edge: i64, size: i32, half: i32) -> Self {
            use crate::regional::field::{hash, unit};
            let q = edge.div_euclid(16);
            let mut clusters = Vec::new();
            for z in q - 4..q + 4 {
                for x in q - 4..q + 4 {
                    let cell = I64Vec2::new(x, z);
                    let h = |k: u64| hash(seed, cell, (1320 << 32) | k);
                    let center = cell * 16
                        + I64Vec2::new((h(1) % 16) as i64, (h(2) % 16) as i64);
                    let lobes = [4, 7, 10].map(|i| {
                        glam::Vec3::from_array(
                            [i, i + 1, i + 2].map(|k| unit(h(k)) - 0.5),
                        )
                    });
                    clusters.push((center, lobes));
                }
            }
            Self {
                clusters,
                size,
                half,
            }
        }

        /// Scan origins in signed Z/X order without a tile index, bitmap, span or early fill.
        fn owner(&self, p: I64Vec2, dy: i32) -> Option<I64Vec2> {
            if dy.abs() > self.half {
                return None;
            }
            self.clusters.iter().find_map(|&(center, lobes)| {
                let d = p - center;
                if d.abs().max_element() > i64::from(self.size) {
                    return None;
                }
                let v = glam::Vec3::new(
                    d.x as f32 / self.size as f32,
                    dy as f32 / self.half as f32,
                    d.y as f32 / self.size as f32,
                );
                let sphere = |l2: f32, r2: f32| (1. - l2 / r2).max(0.);
                let mut strength = sphere(v.length_squared(), 0.64);
                for lobe in lobes {
                    strength += sphere(v.distance_squared(lobe), 0.25);
                }
                (strength >= 0.40)
                    .then(|| center.div_euclid(I64Vec2::splat(16)))
            })
        }
    }

    /// Stitch all four stacks and check every winner and host against the unsliced field.
    #[test]
    fn veins_signed_corners_match_exhaustive_origins() {
        use crate::WindowKey;
        let (rules, _) = pack();
        let blocks = rules.blocks.0.as_ref();
        let mut config: WorldgenConfig =
            serde_json::from_str(&rules.worldgen.0).unwrap();
        // S=136. Every cluster centers on the second layer's floor, so its
        // body straddles the lowest in-world layer boundary.
        config.height_spline = vec![[0., -8.]];
        config.sea_level = Some(144);
        let center = ChunkPos::MIN_Y * Chunk::SIZE + Chunk::SIZE;
        config.mountain_frequency = 0.;
        config.detail_frequency = 0.;
        config.cave_threshold = 0.;
        config.tree_chance = 0.;
        config.ruins = None;
        let geology = config.geology.as_mut().unwrap();
        geology.basin = [[Rock::Limestone, Rock::Marble, Rock::Granite]; 3];
        geology.top_thickness = [136 - center + 1; 2];
        // Keep marble through the entire lower slice, down to the world floor.
        geology.middle_thickness = [Chunk::SIZE + 1; 2];
        config.ores.retain(|o| o.salt == 1320);
        let window = &mut config.ores[0].windows[0];
        window.rarity = 1;
        window.density = 1.;
        window.size = 6;
        window.half_height = Some(6);
        window.min_depth = 136 - center - 6;
        window.max_depth = 136 - center + 6;
        let states = ["marble", "limestone"].map(|host| {
            let raw = blocks.state_by_name(&format!("{host}_raw")).unwrap();
            let ore = blocks
                .state_by_name(&format!("ore_lapis_lazuli[host={host}]"))
                .unwrap();
            (raw, ore)
        });
        for (edge, seed) in [
            (-512_i32, 20261377),
            (-32, 20262420),
            (0, 20261163),
            (32, 20261551),
            (512, 20261152),
        ] {
            config.seed = seed;
            let field = LapisField::around(seed, i64::from(edge), 6, 6);
            let ids = Palette::try_from((&config, blocks)).unwrap();
            let corner = I64Vec2::splat(i64::from(edge));
            let crossing = I64Vec2::splat(i64::from(edge.div_euclid(16) - 1));
            let mut hits = [[0; 2]; 4];
            let mut crossing_cuts = 0;
            for (quadrant, (dx, dz)) in [(-32, -32), (0, -32), (-32, 0), (0, 0)]
                .into_iter()
                .enumerate()
            {
                let region =
                    Region::build(&config, Region::key(edge + dx, edge + dz));
                let origin = corner + I64Vec2::new(dx.into(), dz.into());
                let tile = Tile::build(&config, &region, &ids, origin);
                let slices = [center - Chunk::SIZE, center]
                    .map(|y| tile.slice(y, &ids, config.dirt_depth));
                for (i, column) in tile.columns.iter().enumerate() {
                    let p =
                        origin + I64Vec2::new((i % 32) as i64, (i / 32) as i64);
                    let mut cut = [false; 2];
                    for y in center - Chunk::SIZE..center + Chunk::SIZE {
                        let layer = usize::from(y >= center);
                        let (raw, ore) = states[layer];
                        let owner = field.owner(p, y - center);
                        let winner = column.winner(p, y, tile.veins.at(i));
                        let reference = owner.map(|q| {
                            ((1320, q.y, q.x, WindowKey::Normal), ore)
                        });
                        assert_eq!(winner, reference, "owner at {p}, {y}");
                        let row = usize::try_from(y.rem_euclid(32)).unwrap();
                        let local =
                            LocalPos::from_index(i + row * BiomeTile::CELLS)
                                .unwrap();
                        assert_eq!(
                            slices[layer].get(local),
                            if owner.is_some() { ore } else { raw },
                            "at {p}, {y}"
                        );
                        if owner == Some(crossing) {
                            hits[quadrant][layer] += 1;
                            cut[layer] = true;
                        }
                    }
                    crossing_cuts += usize::from(cut == [true, true]);
                }
            }
            let left_hits: i32 = hits[0].iter().chain(&hits[2]).sum();
            let right_hits: i32 = hits[1].iter().chain(&hits[3]).sum();
            assert!(left_hits > 0 && right_hits > 0 && crossing_cuts > 0);
            assert!(hits.iter().flatten().all(|&n| n > 0));
            println!(
                "edge {edge} q={crossing} quadrants={hits:?} left={left_hits} right={right_hits} crossing_cuts={crossing_cuts}"
            );
        }
    }

    /// Compare an unsliced world-space scan to both aligned chunks and misaligned test slices.
    #[test]
    fn prefix_and_uniform_match_reference() {
        let (rules, mut config) = pack();
        let blocks = rules.blocks.0.as_ref();
        let defaults: WorldgenConfig =
            serde_json::from_str(&rules.worldgen.0).unwrap();
        let mut lapis =
            defaults.ores.into_iter().find(|o| o.salt == 1320).unwrap();
        // Rebuild the TERRAIN_REVISION 13 layout 128 blocks higher, above the
        // Y=0 world floor: S=G=264 under a three-block sea.
        config.sea_level = Some(267);
        config.height_spline = vec![[0., -3.]];
        config.mountain_frequency = 0.;
        config.detail_frequency = 0.;
        config.tree_chance = 0.;
        config.ruins = None;
        config.cave_frequency = 0.;
        let geology = config.geology.as_mut().unwrap();
        geology.basin = [[Rock::Granite, Rock::Marble, Rock::Limestone]; 3];
        geology.top_thickness = [36; 2];
        geology.middle_thickness = [101; 2];
        let region = Region::build(&config, (-1, -1));
        let origin = I64Vec2::splat(-32);
        // With zero cave frequency the deep tunnel is a flat layer. Its floor
        // and roof cells stay solid and can expose ore.
        const CAVE_FLOOR: i32 = 176;
        const CAVE_ROOF: i32 = 196;
        const CAVE: i32 = (CAVE_FLOOR + CAVE_ROOF) / 2;

        // Both the mixed 224..255 slice and the mineralized basement are below
        // the cover. The last cluster has its center below the playable floor.
        for (center_y, half, caves) in [
            (None, 8, false),
            (Some(50), 8, false),
            (Some(128), 8, false),
            (Some(CAVE), 24, true),
            (Some(-2), 8, false),
        ] {
            config.cave_threshold = if caves { 1. } else { 0. };
            config.ores.clear();
            if let Some(y) = center_y {
                let w = &mut lapis.windows[0];
                w.rarity = 1;
                w.density = 1.;
                w.size = 10;
                w.half_height = Some(half);
                w.min_depth = 264 - y - half;
                w.max_depth = 264 - y + half;
                config.ores.push(lapis.clone());
            }
            let ids = Palette::try_from((&config, blocks)).unwrap();
            let tile = Tile::build(&config, &region, &ids, origin);
            let slice = |y| tile.slice(y, &ids, config.dirt_depth);
            let limestone = blocks.state_by_name("limestone_raw").unwrap();
            if center_y.is_none() {
                assert_eq!(slice(0), Chunk::Uniform(limestone));
                assert!(slice(224).uniform().is_none());
            }
            let field = LapisField::around(config.seed, 0, 10, half);
            let mut reference = vec![BlockId::AIR; 288 * BiomeTile::CELLS];
            let mut strata = Stratigraphy::from((&config, &region));
            let mut ore = 0;
            let mut exposed = [0; 2];
            for z in 0..32 {
                for x in 0..32 {
                    let p = origin + I64Vec2::new(x, z);
                    let surface = region.surface(&config, p);
                    let layers = strata.layers(p).unwrap();
                    assert_eq!(
                        (surface.terrain.ground, layers.cuts),
                        (264, [228, 127])
                    );
                    let passages = surface.caves(&config, p, &ids);
                    for y in 0..288 {
                        let mut state = if y > 267 {
                            BlockId::AIR
                        } else if y > 264 {
                            ids.water
                        } else {
                            surface.substrate(
                                y,
                                &ids,
                                config.dirt_depth,
                                Some(&layers),
                            )
                        };
                        if let Some(c) = passages
                            .iter()
                            .flatten()
                            .find(|c| c.floor < y && y < c.roof)
                        {
                            state = if y == c.floor + 1 {
                                c.feature
                            } else {
                                BlockId::AIR
                            };
                        } else if let Some(cy) = center_y
                            && field.owner(p, y - cy).is_some()
                        {
                            let host =
                                if y < 128 { "limestone" } else { "marble" };
                            state = blocks
                                .state_by_name(&format!(
                                    "ore_lapis_lazuli[host={host}]"
                                ))
                                .unwrap();
                            ore += 1;
                            exposed[0] += usize::from(y == CAVE_FLOOR);
                            exposed[1] += usize::from(y == CAVE_ROOF);
                        }
                        let column = usize::try_from(z * 32 + x).unwrap();
                        let height = usize::try_from(y).unwrap();
                        reference[column + height * BiomeTile::CELLS] = state;
                    }
                }
            }
            assert_eq!(ore > 0, center_y.is_some());
            if caves {
                assert!(exposed.iter().all(|&n| n > 0));
            }
            // The second half of each offset slice crosses a layer mask boundary.
            for start in (0..288).step_by(32).chain([22, 117, 143]) {
                let actual = slice(start);
                let base = usize::try_from(start).unwrap() * BiomeTile::CELLS;
                for i in 0..Chunk::VOLUME {
                    let local = LocalPos::from_index(i).unwrap();
                    assert_eq!(
                        actual.get(local),
                        reference[base + i],
                        "center={center_y:?} start={start} local={local:?}"
                    );
                }
            }
            println!(
                "center {center_y:?}, ore {ore}, cave floor/roof {exposed:?}"
            );
        }
    }

    /// The default seed has extrusive rock 83 blocks below a ridge, one cell above slate.
    /// TERRAIN_REVISION 14 puts the deepest such sample on this andesite ridge.
    #[test]
    fn geology_natural_ridge_exposes_a_deep_extrusive_layer() {
        let (rules, config) = pack();
        let blocks = rules.blocks.0.as_ref();
        let ids = Palette::try_from((&config, blocks)).unwrap();
        let (x, z) = (4820, 1104);
        let region = Region::build(&config, Region::key(x, z));
        let point = I64Vec2::new(i64::from(x), i64::from(z));
        let strata = Stratigraphy::from((&config, &region))
            .layers(point)
            .unwrap();
        assert_eq!((strata.smooth, strata.cuts), (305, [283, 251]));
        assert_eq!(strata.rocks, [Rock::Andesite, Rock::Slate, Rock::Granite]);
        let origin = point.div_euclid(I64Vec2::splat(32)) * 32;
        let tile = Tile::build(&config, &region, &ids, origin);
        let ground = tile.at(x, z).terrain.ground;
        assert_eq!(ground, 367);
        for (y, material) in [
            (ground - 83, "andesite_raw"),
            (283, "slate_raw"),
            (252, "slate_raw"),
            (251, "granite_raw"),
        ] {
            let (pos, local) = ChunkPos::from_world(glam::IVec3::new(x, y, z));
            let chunk = tile.slice(pos.origin().y, &ids, config.dirt_depth);
            assert_eq!(blocks.block_of(chunk.get(local)).name.path(), material);
        }
    }
}
