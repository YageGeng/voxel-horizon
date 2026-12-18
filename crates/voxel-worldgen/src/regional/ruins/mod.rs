//! Each coarse cell owns one decision. Only the final writes know which tile requested it.
mod layout;

use super::{
    PROBE_REACH, ROOT_MARGIN, RUIN_RADIUS, SITE_SPACING, column::Column,
    ecology::MIN_CAVE_ROOF_DEPTH, erosion::Region, field::hash,
    geology::Stratigraphy, palette::Palette, profile::Cover, surface::Surface,
    trees::Woodland,
};
use crate::{Biome, RuinKind, TerrainSurface, WaterBody, WorldgenConfig};
use glam::{I64Vec2, IVec2, IVec3};
use layout::{Cell, Clearance, Layout};
use std::collections::BTreeMap;
use typed_builder::TypedBuilder;
use voxel_block::BlockId;
use voxel_chunk::{Chunk, ChunkPos};

const GRID: i64 = 64;
const SEPARATION: i64 = 28;
const RAY: i64 = 9;
const MAX_SHIFT: i64 = RAY - 3;
// Only a bridgehead can move off its raw anchor. A larger land plan never shifts.
const BRIDGE_RADIUS: i64 = 2;
const MARGIN: i64 = MAX_SHIFT + BRIDGE_RADIUS;
const HEIGHT: usize = 7;
// Slicing carves strictly below the roof. Even the deepest footing stays intact.
const FOUNDATION_DEPTH: i32 = 2;
const _: () = assert!(MIN_CAVE_ROOF_DEPTH >= FOUNDATION_DEPTH);
const MAX_WRITES: usize = 128;
const AREA: usize = ((2 * RUIN_RADIUS + 1) * (2 * RUIN_RADIUS + 1)) as usize;
const FACINGS: [I64Vec2; 4] =
    [I64Vec2::Y, I64Vec2::X, I64Vec2::NEG_Y, I64Vec2::NEG_X];

// Shoreline tests run before the tile intersection. Even the longest possible
// shift, follow-up water probe and climate anchor fit within the tree budget.
const _: () =
    assert!(MARGIN + MAX_SHIFT + 4 + SITE_SPACING <= PROBE_REACH as i64);
const _: () = assert!(Chunk::SIZE as i64 + 2 * MARGIN < GRID);
const _: () = assert!(RUIN_RADIUS <= MARGIN);
const _: () =
    assert!(SEPARATION - 2 * MAX_SHIFT > 2 * RUIN_RADIUS && SEPARATION < GRID);

/// Outcome of surveying one 64×64 cell, even when the chosen bank lies in a neighboring cell.
#[derive(Debug)]
pub struct RuinSurvey {
    /// Original position before the river search and spacing decision.
    pub anchor: IVec2,
    /// The complete site or the first stage that ruled it out.
    pub site: Result<RuinSite, RuinRejection>,
}

/// Reasons a candidate contributes no structure to the natural terrain.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RuinRejection {
    /// A neighboring raw anchor has priority.
    Spacing,
    /// Density, habitat, terrain or support ruled out selection.
    Unselected,
    /// The selected footprint failed its final clearance check.
    Obstructed,
}

/// A complete uncut structure for seed surveys and content previews, in world coordinates.
#[derive(Debug, TypedBuilder)]
pub struct RuinSite {
    pub kind: RuinKind,
    /// Horizontal center at the uphill datum, one block above the highest ground.
    pub center: IVec3,
    /// Local +Z and +X axes, including the selected reflection.
    pub front: IVec2,
    pub right: IVec2,
    /// Lowest course before burial by the hillside.
    pub floor: i32,
    /// Actual building blocks and decorations, excluding empty openings and intact soil.
    pub blocks: Vec<(IVec3, BlockId)>,
}

impl super::Terrain {
    /// Use the anchor's region without populating the much larger near-field tile cache.
    pub(crate) fn survey_ruin(&self, point: IVec2) -> Option<RuinSurvey> {
        self.palette.ruins.as_ref()?;
        let key = Region::key(point.x, point.y);
        let region = self.regions.get(key, || Region::build(&self.config, key));
        let survey = Survey::new(
            &self.config,
            &region,
            &self.palette,
            I64Vec2::ZERO,
            &[],
        )?;
        let cell = point.as_i64vec2().div_euclid(I64Vec2::splat(GRID));
        let anchor = survey.anchor(cell);
        let site = survey.resolve(cell, anchor, |_| true).map(|site| {
            // A centered tile contains the entire approved footprint, including shifted landings.
            let plot = site.plot;
            let origin =
                plot.center - I64Vec2::splat(i64::from(Chunk::SIZE / 2));
            let mut writes = Vec::new();
            // The public survey exposes only building materials, never the tile exclusion mask.
            survey.emit(&site, origin, &mut writes, &mut [0; 16]);
            let blocks = writes
                .into_iter()
                .map(|write| {
                    let index = i32::from(write.column);
                    let at = origin.as_ivec2()
                        + IVec2::new(index % Chunk::SIZE, index / Chunk::SIZE);
                    (IVec3::new(at.x, write.y, at.y), write.state)
                })
                .collect();
            let center = plot.center.as_ivec2();
            RuinSite::builder()
                .kind(plot.layout.kind)
                .center(IVec3::new(center.x, site.base, center.y))
                .front(plot.front.as_ivec2())
                .right(plot.right.as_ivec2())
                .floor(site.floor)
                .blocks(blocks)
                .build()
        });
        Some(RuinSurvey {
            anchor: anchor.as_ivec2(),
            site,
        })
    }
}

/// Pre-resolved states live as long as the terrain palette.
#[derive(TypedBuilder)]
pub(super) struct Ruins {
    layouts: BTreeMap<RuinKind, Layout>,
    cobble: BlockId,
    // Separate the wall palette from fallen stones and level deck footings.
    mossy: BlockId,
    bricks: BlockId,
    planks: BlockId,
    stump: BlockId,
    beam: [BlockId; 2],
    plants: [BlockId; 2],
    clearance: Box<[Clearance]>,
}

/// Absolute height and a tile-local column let all vertical slices share one decision.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Write {
    pub y: i32,
    // A 32x32 tile only needs ten index bits. Keep a cached write to eight bytes.
    pub column: u16,
    pub state: BlockId,
}

// A full tile may retain four sites, so keep the cache cost independent of pointer width.
const _: () = assert!(size_of::<Write>() == 8);

/// Choose the collapsed flank once per site, keeping the entrance on the forward axis.
#[derive(Clone, Copy, TypedBuilder)]
struct Plot<'a> {
    center: I64Vec2,
    front: I64Vec2,
    right: I64Vec2,
    layout: &'a Layout,
}

/// The deck follows the uphill edge, while ruined walls start at the downhill edge.
#[derive(TypedBuilder)]
struct Site<'a> {
    plot: Plot<'a>,
    base: i32,
    floor: i32,
    ground: [i32; AREA],
    // A blocked landing still wins selection. Apply the veto only after choosing a site.
    scatter_blocked: bool,
}

/// Probe through one regional solve only, including all off-tile columns.
#[derive(TypedBuilder)]
pub(super) struct Survey<'a> {
    config: &'a WorldgenConfig,
    region: &'a Region,
    ids: &'a Palette,
    plans: &'a Ruins,
    // Borrow the unmodified tile only for this survey. No neighbor loads or retained copies.
    origin: I64Vec2,
    columns: &'a [Column],
}

impl TerrainSurface {
    /// A buried water level, lake or ocean cannot supply an exposed river bank.
    fn river_level(self) -> Option<i32> {
        match self.water {
            Some((WaterBody::River, level)) if level > self.ground => {
                Some(level)
            },
            _ => None,
        }
    }

    /// Require water two cells out and at least one wet flank, all on one gentle reach.
    /// Survey tools can use the same river reach criteria before planning a crossing.
    pub fn landing_level(self, ahead: Self, sides: [Self; 2]) -> Option<i32> {
        let level = self.river_level()?;
        let next = ahead.river_level()?;
        let sides = sides.map(Self::river_level);
        if sides == [None, None] {
            return None;
        }
        let mut low = next.min(level);
        let mut high = next.max(level);
        for side in sides.into_iter().flatten() {
            low = low.min(side);
            high = high.max(side);
        }
        (high.abs_diff(low) <= 1).then_some(level)
    }
}

impl RuinKind {
    /// Keep woodland cottages and open stone circles away from the opposite side of an ecotone.
    fn fits(self, biome: Biome) -> bool {
        let woods = matches!(biome, Biome::Forest | Biome::MixedForest);
        let grass = matches!(
            biome,
            Biome::Plains | Biome::Meadow | Biome::AlpineMeadow
        );
        match self {
            Self::Cottage => woods,
            Self::StandingStones
            | Self::Enclosure
            | Self::Longhouse
            | Self::Well
            | Self::Gateway => grass,
            Self::Bridgehead => true,
            Self::Terrace | Self::Watchtower | Self::Chimney => grass || woods,
        }
    }
}

impl Plot<'_> {
    /// Rotate local offsets in integer space, including across signed world seams.
    fn point(self, offset: I64Vec2) -> I64Vec2 {
        // Reuse the same signed basis for terrain probes, clearance and clipped output.
        self.center + self.right * offset.x + self.front * offset.y
    }
}

impl<'a> Survey<'a> {
    /// Skip packs without plans before computing any coarse-grid keys.
    pub(super) fn new(
        config: &'a WorldgenConfig,
        region: &'a Region,
        ids: &'a Palette,
        origin: I64Vec2,
        columns: &'a [Column],
    ) -> Option<Self> {
        Some(
            Self::builder()
                .config(config)
                .region(region)
                .ids(ids)
                .plans(ids.ruins.as_ref()?)
                .origin(origin)
                .columns(columns)
                .build(),
        )
    }

    /// Reuse only exact world positions within this tile, never wrap a neighbor into it.
    fn cached(&self, point: I64Vec2) -> Option<&Column> {
        let local = point - self.origin;
        let side = i64::from(Chunk::SIZE);
        if local.min_element() < 0 || local.max_element() >= side {
            return None;
        }
        self.columns
            .get((local.x + side * local.y).cast_unsigned() as usize)
    }

    /// Water rays and terrace gradients only need the bare ground and water levels.
    fn terrain(&self, point: I64Vec2) -> TerrainSurface {
        self.cached(point).map_or_else(
            || self.region.sample(self.config, point).0,
            |column| column.surface.terrain,
        )
    }

    /// Draw each coordinate independently, before checking terrain or competing sites.
    fn anchor(&self, cell: I64Vec2) -> I64Vec2 {
        let offset = |channel| {
            (hash(self.config.seed, cell, channel) % GRID as u64) as i64
        };
        cell * GRID + I64Vec2::new(offset(700), offset(701))
    }

    /// Suppression depends on raw neighbors only. A failed winner leaves an empty gap.
    fn wins(&self, cell: I64Vec2, anchor: I64Vec2) -> bool {
        let key = |q: I64Vec2| (hash(self.config.seed, q, 702), q.x, q.y);
        let priority = key(cell);
        for z in -1..=1 {
            for x in -1..=1 {
                let other = cell + I64Vec2::new(x, z);
                if other != cell
                    && (self.anchor(other) - anchor).abs().max_element()
                        < SEPARATION
                    && key(other) < priority
                {
                    return false;
                }
            }
        }
        true
    }

    /// Stop at the first water on this ray. The front must face at least two
    /// exposed river columns and a second row of water, with no waterfall.
    fn bank(&self, anchor: I64Vec2, front: I64Vec2) -> Option<(I64Vec2, i32)> {
        let (distance, water) = (1..=RAY)
            .map(|d| (d, self.terrain(anchor + d * front)))
            .find(|(_, surface)| surface.water.is_some())?;
        if distance < 3 {
            return None;
        }
        let edge = anchor + distance * front;
        let right = I64Vec2::new(front.y, -front.x);
        let level = water.landing_level(
            self.terrain(edge + front),
            [self.terrain(edge - right), self.terrain(edge + right)],
        )?;
        Some((edge - 3 * front, level))
    }

    /// Check the actual substrate at every support depth, including custom soil materials.
    fn supported(&self, point: I64Vec2, surface: Surface) -> bool {
        let ground = surface.terrain.ground;
        let depth = self.config.dirt_depth;
        // A thin foundation can reach a different rock on every stack. Probe
        // beyond this tile only if a checked cell actually needs the rock ID.
        let layers = if surface.cover == Cover::Gravel
            || surface.raw_top(self.ids, depth) >= ground - FOUNDATION_DEPTH
        {
            self.cached(point).map_or_else(
                || Stratigraphy::from((self.config, self.region)).layers(point),
                |column| column.layers,
            )
        } else {
            None
        };
        // The roof bound above makes an off-tile cave and ore pass unnecessary.
        (ground - FOUNDATION_DEPTH..=ground).all(|y| {
            let id = surface.substrate(y, self.ids, depth, layers.as_ref());
            self.plans.clearance.get(usize::from(id.0))
                == Some(&Clearance::Support)
        })
    }

    /// Mirror the plan across the approach without changing its anchor or river probes.
    fn plot(
        &self,
        center: I64Vec2,
        front: I64Vec2,
        layout: &'a Layout,
    ) -> Plot<'a> {
        let right = I64Vec2::new(front.y, -front.x);
        let mirror = hash(self.config.seed, center, 707).is_multiple_of(3);
        Plot::builder()
            .center(center)
            .front(front)
            .right(if mirror { -right } else { right })
            .layout(layout)
            .build()
    }

    /// Reject unsupported terrain over the full square, not just the occupied cells.
    fn foundation(
        &self,
        plot: Plot<'a>,
        river: Option<i32>,
    ) -> Option<Site<'a>> {
        let mut ground = [0; AREA];
        let mut low = i32::MAX;
        let mut high = i32::MIN;
        let kind = plot.layout.kind;
        let mut habitat = 0;
        let mut scatter_blocked = false;
        // A terrace follows the fall line. All other buildings need nearly level ground.
        let grade = if kind == RuinKind::Terrace { 3 } else { 1 };
        for (stack, height) in plot.layout.stacks.iter().zip(&mut ground) {
            let p = plot.point(stack.offset);
            // A large plan may reuse all 121 surface samples. The off-tile
            // fallback uses the same region, so the first requesting chunk cannot bias it.
            let cached = self.cached(p);
            let surface = cached.map_or_else(
                || self.region.surface(self.config, p),
                |column| column.surface,
            );
            let suitable = kind.fits(surface.biome);
            habitat += usize::from(suitable);
            *height = surface.terrain.ground;
            low = low.min(*height);
            high = high.max(*height);
            if surface.terrain.water.is_some()
                || !(matches!(surface.cover, Cover::Meadow | Cover::Mud)
                    // Only a dry bridge approach may use the former shoreline sand.
                    || river.is_some() && matches!(surface.cover, Cover::Sand | Cover::Gravel))
                || (p == plot.center && !suitable)
                || high - low > grade
                || low - FOUNDATION_DEPTH < ChunkPos::MIN_Y * Chunk::SIZE
                || high + plot.layout.height >= ChunkPos::MAX_Y * Chunk::SIZE
            {
                return None;
            }
            if let Some(level) = river
                && stack.offset == I64Vec2::new(0, 2)
                && !(0..=3).contains(&(*height - level))
            {
                return None;
            }
            if !self.supported(p, surface) {
                return None;
            }
            // Reuse this surface after the cheap rejection checks. Empty stacks and
            // optional plants never veto a site, and one obstruction is conclusive.
            if !scatter_blocked
                && !matches!(stack.layers[0], Cell::Empty | Cell::Plant)
            {
                let feature = cached.map_or_else(
                    || surface.scatter(self.config, p, self.ids),
                    |column| column.feature,
                );
                scatter_blocked =
                    self.plans.clearance.get(usize::from(feature.0))
                        != Some(&Clearance::Replaceable);
            }
        }
        // Keep both grades so exposed wall courses can disappear into the slope
        // without replacing any intact soil or raising the rubble on pedestals.
        (habitat > plot.layout.stacks.len() / 2).then(|| {
            Site::builder()
                .plot(plot)
                .base(high + 1)
                .floor(low + 1)
                .ground(ground)
                .scatter_blocked(scatter_blocked)
                .build()
        })
    }

    /// Orient the retaining wall across the steepest descent, with seeded ties.
    fn downhill(
        &self,
        anchor: I64Vec2,
        fronts: [I64Vec2; 4],
    ) -> Option<I64Vec2> {
        let radius = RuinKind::Terrace.shape().1;
        let ground = |f| self.terrain(anchor + radius * f).ground;
        let [a, b, c, d] = fronts.map(ground);
        let mut drop = 1;
        let mut result = None;
        for (front, difference) in
            fronts.into_iter().zip([c - a, d - b, a - c, b - d])
        {
            if difference > drop {
                drop = difference;
                result = Some(front);
            }
        }
        result
    }

    /// Choose once from the local habitat. A failed foundation or blocked crown never rerolls.
    fn inland(
        &self,
        anchor: I64Vec2,
        fronts: [I64Vec2; 4],
        biome: Biome,
    ) -> Option<Plot<'a>> {
        use RuinKind::*;
        let layouts = &self.plans.layouts;
        if !Terrace.fits(biome) {
            return None;
        }
        // Open ground lacks the tree veto that spaces woodland sites. Thin it independently
        // of the layout draw, and reserve only half those opportunities for hillside stairs.
        let density = hash(self.config.seed, anchor, 715);
        if !Cottage.fits(biome) && !density.is_multiple_of(3) {
            return None;
        }
        if density.is_multiple_of(6)
            && let Some(layout) = layouts.get(&Terrace)
            && let Some(front) = self.downhill(anchor, fronts)
        {
            return Some(self.plot(anchor, front, layout));
        }
        // Forest clearings keep a higher share of cottages. Open meadows have room for
        // longer buildings, livestock enclosures and the complete ring of standing stones.
        let draw = hash(self.config.seed, anchor, 710);
        let kind = if Cottage.fits(biome) {
            match draw % 4 {
                0 => Chimney,
                1 => Watchtower,
                _ => Cottage,
            }
        } else {
            match draw % 8 {
                0 | 1 => Longhouse,
                2 => Enclosure,
                3 => Well,
                4 => Gateway,
                5 => StandingStones,
                6 => Watchtower,
                _ => Chimney,
            }
        };
        // Preserve woodland generation for custom packs with just the original two plans.
        let layout = layouts.get(&kind).or_else(|| layouts.get(&Cottage))?;
        layout
            .kind
            .fits(biome)
            .then(|| self.plot(anchor, fronts[0], layout))
    }

    /// Pick a single site before applying tile ownership, scatter or tree vetoes.
    fn choose(&self, cell: I64Vec2, anchor: I64Vec2) -> Option<Site<'a>> {
        // Keep every water probe in bounds. The selected site also needs a complete root halo.
        let edge = MAX_SHIFT + 4;
        if anchor.min_element() < i64::from(i32::MIN) + edge
            || anchor.max_element() > i64::from(i32::MAX) - edge
        {
            return None;
        }
        let surface = self.cached(anchor).map_or_else(
            || self.region.surface(self.config, anchor),
            |column| column.surface,
        );
        if surface.terrain.water.is_some() {
            return None;
        }
        let mut fronts = FACINGS;
        fronts.rotate_left((hash(self.config.seed, cell, 703) % 4) as usize);
        if self.config.sea_level.is_some() {
            for front in fronts {
                if let Some((center, level)) = self.bank(anchor, front)
                    && let Some(site) = self.foundation(
                        // The signed basis keeps the landing on the same river cell.
                        self.plot(
                            center,
                            front,
                            self.plans.layouts.get(&RuinKind::Bridgehead)?,
                        ),
                        Some(level),
                    )
                {
                    return Some(site);
                }
            }
        }
        self.foundation(self.inland(anchor, fronts, surface.biome)?, None)
    }

    /// A single blocked stack vetoes the whole plan, even across a tile or region seam.
    fn clear(&self, site: &Site<'_>) -> bool {
        let plot = site.plot;
        let radius = plot.layout.radius;
        let edge = radius + ROOT_MARGIN;
        if site.scatter_blocked
            || plot.center.min_element() < i64::from(i32::MIN) + edge
            || plot.center.max_element() > i64::from(i32::MAX) - edge
        {
            return false;
        }
        let woods = Woodland {
            config: self.config,
            region: self.region,
            origin: plot.center - I64Vec2::splat(radius),
        };
        !woods.obstructs(
            (2 * radius + 1) as i32,
            // A terrace can expose masonry three courses below its uphill edge.
            (site.base - 1).min(site.floor),
            site.base + plot.layout.height - 1,
        )
    }

    /// Grow only on empty dry soil, leaving the original scatter and sand intact.
    fn plant(&self, point: I64Vec2) -> BlockId {
        if self.config.blocks.flora.is_none() {
            return BlockId::AIR;
        }
        // Owned columns already carry their scatter. Uncached surveys use the same rule.
        let (cover, scatter) = self.cached(point).map_or_else(
            || {
                let surface = self.region.surface(self.config, point);
                (surface.cover, surface.scatter(self.config, point, self.ids))
            },
            |column| (column.surface.cover, column.feature),
        );
        if !matches!(cover, Cover::Meadow | Cover::Mud)
            || scatter != BlockId::AIR
        {
            return BlockId::AIR;
        }
        let [grass, fern] = self.plans.plants;
        if hash(self.config.seed, point, 709).is_multiple_of(3) {
            grass
        } else {
            fern
        }
    }

    /// Materialize only the owned stacks, using absolute coordinates for every draw.
    fn emit(
        &self,
        site: &Site<'_>,
        origin: I64Vec2,
        writes: &mut Vec<Write>,
        footprint: &mut [u64; 16],
    ) {
        let plot = site.plot;
        let materials = self.plans;
        let [along_z, along_x] = materials.beam;
        // Mirroring the bank leaves the beam's longitudinal axis unchanged.
        let beam = if plot.front.x == 0 { along_z } else { along_x };
        for (stack, &ground) in plot.layout.stacks.iter().zip(&site.ground) {
            let point = plot.point(stack.offset);
            let local = point - origin;
            if local.min_element() < 0
                || local.max_element() >= i64::from(Chunk::SIZE)
            {
                continue;
            }
            let column =
                u16::try_from(local.x + local.y * i64::from(Chunk::SIZE))
                    .expect("clipped tile column fits u16");
            // Reserve the rotated stack before skipping a courtyard, a door,
            // a crumbled stone or an optional plant that leaves no write.
            *footprint
                .get_mut(usize::from(column / 64))
                .expect("tile word") |= 1 << (column % 64);
            // Piers and lintels share one datum even when they cross a tile seam.
            // Only the bridge deck stays raised. Loose floorboards lie on the ground.
            let bottom = match stack.layers[0] {
                Cell::Empty => continue,
                Cell::Wall | Cell::Vine | Cell::Opening => site.floor,
                Cell::Deck => site.base,
                _ => ground + 1,
            };
            if bottom > ground + 1 {
                writes.push(Write {
                    y: ground + 1,
                    column,
                    state: materials.cobble,
                });
            }
            // Weather and rubble share a world position, with independent draw channels.
            let draw = |channel| hash(self.config.seed, point, channel);
            for (dy, cell) in stack.layers.into_iter().enumerate() {
                let y = bottom + dy as i32;
                if y <= ground {
                    continue;
                }
                let state = match cell {
                    Cell::Empty => break,
                    // Leave the open arch intact even if the plan crosses a vertical cut.
                    Cell::Opening => continue,
                    // Shade follows world north (-Z), independent of the mirrored plan.
                    Cell::Wall => stack.wall(
                        materials,
                        dy,
                        y == ground + 1,
                        point.y < plot.center.y,
                        draw,
                    ),
                    // Only terminal stones can crumble. A missing one leaves real air or grass.
                    Cell::Rubble if draw(708).is_multiple_of(3) => break,
                    Cell::Rubble | Cell::Cobble => materials.cobble,
                    Cell::Plant => self.plant(point),
                    // Only a lone exposed vine can use the non-chain ceiling sprite.
                    Cell::Vine
                        if stack.layers.get(dy + 1) != Some(&Cell::Vine)
                            && (y == ground + 1
                                || stack.layers.get(dy.saturating_sub(1))
                                    != Some(&Cell::Vine))
                            && self.ids.ensnaring_vines != BlockId::AIR =>
                    {
                        self.ids.ensnaring_vines
                    },
                    Cell::Vine => self.ids.liana,
                    Cell::Plank | Cell::Deck => materials.planks,
                    Cell::Stump => materials.stump,
                    Cell::Beam => beam,
                };
                // Missing optional vegetation must not clear an existing cell.
                if state != BlockId::AIR {
                    writes.push(Write { y, column, state });
                }
            }
        }
    }

    /// Share selection and veto order with whole-site surveys. A slice can still skip the
    /// expensive woodland check once the final footprint is known to miss its tile.
    fn resolve(
        &self,
        cell: I64Vec2,
        anchor: I64Vec2,
        intersects: impl FnOnce(Plot<'_>) -> bool,
    ) -> Result<Site<'a>, RuinRejection> {
        if !self.wins(cell, anchor) {
            return Err(RuinRejection::Spacing);
        }
        let site = self
            .choose(cell, anchor)
            .filter(|site| intersects(site.plot))
            .ok_or(RuinRejection::Unselected)?;
        if !self.clear(&site) {
            return Err(RuinRejection::Obstructed);
        }
        Ok(site)
    }

    /// At most four raw anchors can reach one tile. Resolve once, then retain
    /// the sparse writes in storage order for independent vertical slices.
    pub(super) fn writes(&self) -> (Box<[Write]>, [u64; 16]) {
        let origin = self.origin;
        let mut writes = Vec::new();
        // Rejected layouts must leave all their columns available to both kinds of clue.
        let mut footprint = [0; 16];
        let end = origin + I64Vec2::splat(i64::from(Chunk::SIZE - 1));
        let grid = I64Vec2::splat(GRID);
        let first = (origin - I64Vec2::splat(MARGIN)).div_euclid(grid);
        let last = (end + I64Vec2::splat(MARGIN)).div_euclid(grid);
        for z in first.y..=last.y {
            for x in first.x..=last.x {
                let cell = I64Vec2::new(x, z);
                let anchor = self.anchor(cell);
                let distance =
                    |p: I64Vec2| (p - p.clamp(origin, end)).abs().max_element();
                if distance(anchor) <= MARGIN
                    && let Ok(site) = self.resolve(cell, anchor, |plot| {
                        distance(plot.center) <= plot.layout.radius
                    })
                {
                    // Clip after resolving the full footprint so every slice shares the same ruin.
                    self.emit(&site, origin, &mut writes, &mut footprint);
                }
            }
        }
        // Discard spare capacity before this immutable list enters the tile cache.
        writes.sort_unstable_by_key(|w| (w.y, w.column));
        (writes.into_boxed_slice(), footprint)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Rock, regional::column::Tile};
    use std::path::Path;
    use voxel_assets::ContentRules;

    /// Empty openings, crumbled stones and omitted plants still belong to the approved site.
    #[test]
    fn empty_stacks_exclude_hints() {
        let rules = ContentRules::load_dir(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/content"),
        )
        .unwrap();
        let mut config: WorldgenConfig =
            serde_json::from_str(&rules.worldgen.0).unwrap();
        config.blocks.flora = None;
        config.tree_chance = 0.;
        config.cave_threshold = 0.;
        let geology = config.geology.as_mut().unwrap();
        geology.basin = [[Rock::Limestone; 3]; 3];
        geology.mountain = [[Rock::Limestone; 3]; 2];
        geology.craton = [[Rock::Limestone; 3]; 2];
        geology.indicators.one_in = 1;
        geology.indicators.cap = 1024;
        geology.indicators.offset = 0;
        geology.indicators.loose_one_in = 1;
        config.ores.retain(|o| o.salt == 1302);
        let w = &mut config.ores[0].windows[0];
        w.rarity = 1;
        w.min_depth = 14;
        w.max_depth = 18;
        w.density = 1.;
        let ids =
            Palette::try_from((&config, rules.blocks.0.as_ref())).unwrap();
        let origin = I64Vec2::new(-32, 1280);
        let region = Region::build(&config, Region::key(-26, 1299));
        let survey = Survey::new(&config, &region, &ids, origin, &[]).unwrap();
        let cell = I64Vec2::new(-1, 20);
        let site = survey.resolve(cell, survey.anchor(cell), |_| true).unwrap();
        assert_eq!(site.plot.layout.kind, RuinKind::Gateway);
        let (masonry, footprint) = survey.writes();
        assert_eq!(footprint.iter().map(|b| b.count_ones()).sum::<u32>(), 81);
        assert!(masonry.len() < site.plot.layout.stacks.len());
        let tile = Tile::build(&config, &region, &ids, origin);
        let mut slices = BTreeMap::new();
        let mut read = |p: I64Vec2, dy: i32| {
            let (x, z) = (p.x as i32, p.y as i32);
            let ground = tile.at(x, z).terrain.ground;
            let (pos, local) =
                ChunkPos::from_world(IVec3::new(x, ground + dy, z));
            slices
                .entry(pos)
                .or_insert_with(|| {
                    tile.slice(pos.origin().y, &ids, config.dirt_depth)
                })
                .get(local)
        };
        let loose = ids[Rock::Limestone].loose;
        let nugget = ids.ores[0].nugget.unwrap();
        let mut outside = [0; 2];
        for z in 0..32 {
            for x in 0..32 {
                let p = origin + I64Vec2::new(x, z);
                if (p - site.plot.center).abs().max_element()
                    > site.plot.layout.radius
                {
                    let state = read(p, 1);
                    outside[0] += usize::from(state == loose);
                    outside[1] += usize::from(state == nugget);
                }
            }
        }
        assert!(outside.into_iter().all(|n| n > 0), "{outside:?}");
        // Every unreserved column on this dry tile received exactly one clue.
        assert_eq!(outside.into_iter().sum::<usize>(), 1024 - 81);
        let mut cases = [0; 4];
        let (mut door_hints, mut courtyard_hints, mut missing_rubble_hints) =
            (0, 0, 0);
        let mut buried = 0;
        for stack in &site.plot.layout.stacks {
            let p = site.plot.point(stack.offset);
            let local = p - origin;
            let index = usize::try_from(local.y * 32 + local.x).unwrap();
            assert_ne!(footprint[index / 64] & (1 << (index % 64)), 0);
            let state = read(p, 1);
            let hint = usize::from(state == loose || state == nugget);
            match stack.layers[0] {
                Cell::Opening => {
                    cases[0] += 1;
                    door_hints += hint;
                },
                Cell::Empty => {
                    cases[1] += 1;
                    courtyard_hints += hint;
                },
                Cell::Rubble if hash(config.seed, p, 708).is_multiple_of(3) => {
                    cases[2] += 1;
                    missing_rubble_hints += hint;
                },
                Cell::Plant => {
                    cases[3] += 1;
                    assert_eq!(state, BlockId::AIR);
                },
                _ => {},
            }
            buried += usize::from(
                rules.blocks.0.block_of(read(p, -16)).name.path()
                    == "ore_malachite",
            );
        }
        assert!(cases.into_iter().all(|n| n > 0), "{cases:?}");
        assert_eq!(
            (door_hints, courtyard_hints, missing_rubble_hints),
            (0, 0, 0)
        );
        assert!(buried > 0);
        // The nearby tile has no approved layout. Even a dense local
        // candidate set must leave all its columns available to the sampler.
        let empty =
            Survey::new(&config, &region, &ids, origin - I64Vec2::X * 32, &[])
                .unwrap();
        let (writes, mask) = empty.writes();
        assert!(writes.is_empty());
        assert_eq!(mask, [0; 16]);
        println!(
            "gateway cases={cases:?}, outside={outside:?}, buried={buried}"
        );
    }
}
