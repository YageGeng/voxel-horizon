//! Each coarse cell owns one decision. Only the final writes know which tile requested it.
mod layout;

use super::{
    PROBE_REACH, ROOT_MARGIN, RUIN_RADIUS, SITE_SPACING, ecology::Cave,
    erosion::Region, field::hash, palette::Palette, profile::Cover,
    surface::Surface, trees::Woodland,
};
use crate::{Biome, TerrainSurface, WaterBody, WorldgenConfig};
use glam::I64Vec2;
use layout::{Clearance, Layout};
use typed_builder::TypedBuilder;
use voxel_block::BlockId;
use voxel_chunk::{Chunk, ChunkPos};

const GRID: i64 = 64;
const SEPARATION: i64 = 28;
const RAY: i64 = 9;
const MAX_SHIFT: i64 = RAY - 3;
const MARGIN: i64 = MAX_SHIFT + RUIN_RADIUS;
const HEIGHT: usize = 3;
const AREA: usize = ((2 * RUIN_RADIUS + 1) * (2 * RUIN_RADIUS + 1)) as usize;
const FACINGS: [I64Vec2; 4] =
    [I64Vec2::Y, I64Vec2::X, I64Vec2::NEG_Y, I64Vec2::NEG_X];

// Shoreline tests run before the tile intersection. Even the longest possible
// shift, follow-up water probe and climate anchor fit within the tree budget.
const _: () =
    assert!(MARGIN + MAX_SHIFT + 4 + SITE_SPACING <= PROBE_REACH as i64);
const _: () = assert!(Chunk::SIZE as i64 + 2 * MARGIN < GRID);
const _: () =
    assert!(SEPARATION - 2 * MAX_SHIFT > 2 * RUIN_RADIUS && SEPARATION < GRID);

/// Pre-resolved states live as long as the terrain palette.
#[derive(TypedBuilder)]
pub(super) struct Ruins {
    cottage: Layout,
    bridgehead: Layout,
    cobble: BlockId,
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

/// Local X is clockwise from the forward axis in the XZ plane.
#[derive(Clone, Copy)]
struct Plot<'a> {
    center: I64Vec2,
    front: I64Vec2,
    layout: &'a Layout,
}

/// Heights include empty parts of the plot, but only occupied stacks get footings.
struct Site<'a> {
    plot: Plot<'a>,
    base: i32,
    ground: [i32; AREA],
}

/// Probe through one regional solve only, including all off-tile columns.
#[derive(TypedBuilder)]
pub(super) struct Survey<'a> {
    config: &'a WorldgenConfig,
    region: &'a Region,
    ids: &'a Palette,
    plans: &'a Ruins,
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
    fn landing_level(self, ahead: Self, sides: [Self; 2]) -> Option<i32> {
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

impl Plot<'_> {
    /// Rotate local offsets in integer space, including across signed world seams.
    fn point(self, offset: I64Vec2) -> I64Vec2 {
        let right = I64Vec2::new(self.front.y, -self.front.x);
        self.center + right * offset.x + self.front * offset.y
    }
}

impl Site<'_> {
    /// Emit only owned occupied columns. Never clear holes or level the surrounding land.
    fn emit(&self, origin: I64Vec2, cobble: BlockId, writes: &mut Vec<Write>) {
        let axis = usize::from(self.plot.front.x != 0);
        for (stack, &ground) in self.plot.layout.stacks.iter().zip(&self.ground)
        {
            let local = self.plot.point(stack.offset) - origin;
            if local.min_element() < 0
                || local.max_element() >= i64::from(Chunk::SIZE)
            {
                continue;
            }
            let column =
                u16::try_from(local.x + local.y * i64::from(Chunk::SIZE))
                    .expect("clipped tile column fits u16");
            for (dy, states) in stack.layers.iter().enumerate() {
                let state = states.get(axis).copied().expect("two beam axes");
                if state == BlockId::AIR {
                    break;
                }
                if dy == 0 && ground + 1 < self.base {
                    writes.push(Write {
                        y: ground + 1,
                        column,
                        state: cobble,
                    });
                }
                writes.push(Write {
                    y: self.base + dy as i32,
                    column,
                    state,
                });
            }
        }
    }
}

impl<'a> Survey<'a> {
    /// Skip packs without plans before computing any coarse-grid keys.
    pub(super) fn new(
        config: &'a WorldgenConfig,
        region: &'a Region,
        ids: &'a Palette,
    ) -> Option<Self> {
        Some(
            Self::builder()
                .config(config)
                .region(region)
                .ids(ids)
                .plans(ids.ruins.as_ref()?)
                .build(),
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
        let sample = |p| self.region.sample(self.config, p).0;
        let (distance, water) = (1..=RAY)
            .map(|d| (d, sample(anchor + d * front)))
            .find(|(_, surface)| surface.water.is_some())?;
        if distance < 3 {
            return None;
        }
        let edge = anchor + distance * front;
        let right = I64Vec2::new(front.y, -front.x);
        let level = water.landing_level(
            sample(edge + front),
            [sample(edge - right), sample(edge + right)],
        )?;
        Some((edge - 3 * front, level))
    }

    /// Tunnels carve the open interval between floor and roof. Require full
    /// ground and both underlying cells even for custom soil materials.
    fn supported(&self, surface: Surface, caves: [Option<Cave>; 3]) -> bool {
        let ground = surface.terrain.ground;
        let bottom = ground - 2;
        !caves
            .iter()
            .flatten()
            .any(|c| c.roof > bottom && c.floor < ground)
            && (bottom..=ground).all(|y| {
                let id = surface.substrate(y, self.ids, self.config.dirt_depth);
                self.plans.clearance.get(usize::from(id.0))
                    == Some(&Clearance::Support)
            })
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
        let mut forest = 0;
        for (stack, height) in plot.layout.stacks.iter().zip(&mut ground) {
            let p = plot.point(stack.offset);
            let surface = self.region.surface(self.config, p);
            let wooded =
                matches!(surface.biome, Biome::Forest | Biome::MixedForest);
            forest += usize::from(wooded);
            *height = surface.terrain.ground;
            low = low.min(*height);
            high = high.max(*height);
            if surface.terrain.water.is_some()
                || !(matches!(surface.cover, Cover::Meadow | Cover::Mud)
                    || river.is_some() && surface.cover == Cover::Sand)
                || (river.is_none() && p == plot.center && !wooded)
                || high - low > 1
                || low - 2 < ChunkPos::MIN_Y * Chunk::SIZE
                || high + HEIGHT as i32 >= ChunkPos::MAX_Y * Chunk::SIZE
            {
                return None;
            }
            if let Some(level) = river
                && stack.offset == I64Vec2::new(0, 2)
                && !(0..=3).contains(&(*height - level))
            {
                return None;
            }
            if !self.supported(surface, surface.caves(self.config, p, self.ids))
            {
                return None;
            }
        }
        (river.is_some() || forest > AREA / 2).then_some(Site {
            plot,
            base: high + 1,
            ground,
        })
    }

    /// Pick a single site before looking at tile ownership, scatter or tree cover.
    fn choose(&self, cell: I64Vec2, anchor: I64Vec2) -> Option<Site<'a>> {
        // Keep every water probe in bounds. The selected site also needs a complete root halo.
        let edge = MAX_SHIFT + 4;
        if anchor.min_element() < i64::from(i32::MIN) + edge
            || anchor.max_element() > i64::from(i32::MAX) - edge
        {
            return None;
        }
        let surface = self.region.surface(self.config, anchor);
        if surface.terrain.water.is_some() {
            return None;
        }
        let mut fronts = FACINGS;
        fronts.rotate_left((hash(self.config.seed, cell, 703) % 4) as usize);
        if self.config.sea_level.is_some() {
            for front in fronts {
                if let Some((center, level)) = self.bank(anchor, front)
                    && let Some(site) = self.foundation(
                        Plot {
                            center,
                            front,
                            layout: &self.plans.bridgehead,
                        },
                        Some(level),
                    )
                {
                    return Some(site);
                }
            }
        }
        if !matches!(surface.biome, Biome::Forest | Biome::MixedForest) {
            return None;
        }
        self.foundation(
            Plot {
                center: anchor,
                front: fronts[0],
                layout: &self.plans.cottage,
            },
            None,
        )
    }

    /// A single blocked stack vetoes the whole plan, even across a tile or region seam.
    fn clear(&self, site: &Site<'_>) -> bool {
        let plot = site.plot;
        let radius = plot.layout.radius;
        let edge = radius + ROOT_MARGIN;
        if plot.center.min_element() < i64::from(i32::MIN) + edge
            || plot.center.max_element() > i64::from(i32::MAX) - edge
        {
            return false;
        }
        for stack in &plot.layout.stacks {
            if stack.layers[0][0] != BlockId::AIR {
                let p = plot.point(stack.offset);
                let surface = self.region.surface(self.config, p);
                let id = surface.scatter(self.config, p, self.ids);
                if self.plans.clearance.get(usize::from(id.0))
                    != Some(&Clearance::Replaceable)
                {
                    return false;
                }
            }
        }
        let woods = Woodland {
            config: self.config,
            region: self.region,
            origin: plot.center - I64Vec2::splat(radius),
        };
        !woods.obstructs(
            (2 * radius + 1) as i32,
            site.base - 1,
            site.base + HEIGHT as i32 - 1,
        )
    }

    /// At most four raw anchors can reach one tile. Resolve once, then retain
    /// the sparse writes in storage order for independent vertical slices.
    pub(super) fn writes(&self, origin: I64Vec2) -> Box<[Write]> {
        let mut writes = Vec::new();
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
                    && self.wins(cell, anchor)
                    && let Some(site) = self.choose(cell, anchor)
                    && distance(site.plot.center) <= site.plot.layout.radius
                    && self.clear(&site)
                {
                    site.emit(origin, self.plans.cobble, &mut writes);
                }
            }
        }
        // Discard spare capacity before this immutable list enters the tile cache.
        writes.sort_unstable_by_key(|w| (w.y, w.column));
        writes.into_boxed_slice()
    }
}

#[cfg(test)]
mod tests;
