//! Direct daylight down a complete vertical stack and the immutable column maps used by mesh workers.

use std::sync::Arc;

use glam::{IVec2, IVec3};
use voxel_block::{BlockDef, BlockId, BlockRegistry, Face};

use crate::{Chunk, ChunkPos, LocalPos};

/// First directly sunlit world Y at each of the 32 × 32 horizontal positions.
#[derive(Clone, Debug)]
pub struct SkyHeights {
    heights: [i16; Self::AREA],
    bounds: [i16; 2],
}

#[expect(
    clippy::indexing_slicing,
    reason = "the local index modulo AREA is inside the height map"
)]
impl SkyHeights {
    /// Bottom of an unobstructed column, including columns outside the horizontal world.
    pub const BOTTOM: i32 = ChunkPos::MIN_Y * Chunk::SIZE;

    const AREA: usize = (Chunk::SIZE * Chunk::SIZE) as usize;

    /// Summarizes the map so above-ground and deeply buried meshes can skip their worker volume.
    fn bounds(heights: &[i16; Self::AREA]) -> [i16; 2] {
        heights
            .iter()
            .fold([i16::MAX, i16::MIN], |[lo, hi], &h| [lo.min(h), hi.max(h)])
    }

    /// Looks up direct sky without reading any voxels above the sample.
    #[must_use]
    pub fn height(&self, local: LocalPos) -> i32 {
        i32::from(self.heights[local.index() % Self::AREA])
    }

    /// Rescans one edited ray, preserving in-flight snapshots when its height changes.
    pub fn rescan(
        self: &mut Arc<Self>,
        local: LocalPos,
        scan: &SkyScan<'_>,
    ) -> i32 {
        let row = local.index() % Self::AREA;
        let old = self.heights[row];
        let (new, _) = scan.height(row);
        if old != new {
            let column = Arc::make_mut(self);
            column.heights[row] = new;
            let [lo, hi] = column.bounds;
            // Only losing a previous extreme requires inspecting the rest of the column.
            column.bounds =
                if (lo == old && new > lo) || (hi == old && new < hi) {
                    Self::bounds(&column.heights)
                } else {
                    [lo.min(new), hi.max(new)]
                };
        }
        i32::from(new)
    }
}

/// Top-down visibility against one complete stack, with layers ordered bottom first.
pub struct SkyScan<'a> {
    /// Includes every in-world layer so missing terrain cannot be mistaken for sky.
    pub layers: [&'a Chunk; SkyScan::LAYERS],
    /// Baked surface coverage used by both direct and scattered light.
    pub registry: &'a BlockRegistry,
}

impl SkyScan<'_> {
    /// Number of chunk layers in the world.
    pub const LAYERS: usize = (ChunkPos::MAX_Y - ChunkPos::MIN_Y) as usize;

    /// Finds the highest closed downward boundary, returning its height and the number of inspected interfaces.
    fn height(&self, row: usize) -> (i16, usize) {
        let mut work = 0;
        let mut above = BlockId::AIR;
        let mut top = ChunkPos::MAX_Y * Chunk::SIZE;
        let blocked = |a, b| {
            self.registry.state(a).transmitted_light(
                Face::Down,
                self.registry.state(b),
                1,
                0,
            ) == 0
        };
        let mut previous = None;
        for &chunk in self.layers.iter().rev() {
            // A restored tall stack can share an immutable chunk repeatedly.
            // Reuse a clear ray only if its incoming boundary is identical.
            if previous.is_some_and(|(last, entry)| {
                std::ptr::eq(last, chunk) && entry == above
            }) {
                top -= Chunk::SIZE;
                continue;
            }
            previous = Some((chunk, above));
            if let Some(id) = chunk.uniform() {
                work += 1;
                if blocked(above, id) {
                    return (top as i16, work);
                }
                if id != BlockId::AIR && blocked(id, id) {
                    return ((top - 1) as i16, work + 1);
                }
                work += usize::from(id != BlockId::AIR);
                above = id;
            } else {
                for y in (0..Chunk::SIZE).rev() {
                    let id = chunk.at_index(
                        row + y.cast_unsigned() as usize * SkyHeights::AREA,
                    );
                    if blocked(above, id) {
                        return (
                            (top - Chunk::SIZE + y + 1) as i16,
                            work + (Chunk::SIZE - y).cast_unsigned() as usize,
                        );
                    }
                    above = id;
                }
                work += Chunk::SIZE as usize;
            }
            top -= Chunk::SIZE;
        }
        (SkyHeights::BOTTOM as i16, work)
    }
}

impl From<&SkyScan<'_>> for SkyHeights {
    /// Bakes the full map once when the streamed stack becomes available.
    fn from(scan: &SkyScan<'_>) -> Self {
        let heights = std::array::from_fn(|row| scan.height(row).0);
        Self {
            bounds: Self::bounds(&heights),
            heights,
        }
    }
}

/// Partial column retained between streaming updates until every ray is known.
#[derive(Default)]
pub struct SkyBake {
    rays: Vec<i16>,
}

impl SkyBake {
    /// Spends the shared interface budget, finishing at most one extra ray before yielding.
    pub fn advance(
        &mut self,
        scan: &SkyScan<'_>,
        remaining: &mut usize,
    ) -> Option<SkyHeights> {
        if self.rays.is_empty() {
            self.rays.reserve_exact(SkyHeights::AREA);
        }
        while *remaining > 0 && self.rays.len() < SkyHeights::AREA {
            let (height, cost) = scan.height(self.rays.len());
            self.rays.push(height);
            *remaining = remaining.saturating_sub(cost);
        }
        if self.rays.len() < SkyHeights::AREA {
            return None;
        }
        let heights = std::mem::take(&mut self.rays)
            .try_into()
            .expect("one height per ray");
        Some(SkyHeights {
            bounds: SkyHeights::bounds(&heights),
            heights,
        })
    }

    /// Refreshes an already scanned ray; future rows will read the new voxel data directly.
    pub fn refresh(&mut self, local: LocalPos, scan: &SkyScan<'_>) {
        let row = local.index() % SkyHeights::AREA;
        if let Some(height) = self.rays.get_mut(row) {
            *height = scan.height(row).0;
        }
    }
}

/// The nine column maps covering a mesh and its bounded scatter radius.
#[derive(Clone, Debug, Default)]
pub struct SkyNeighborhood([Option<Arc<SkyHeights>>; 9]);

impl SkyNeighborhood {
    /// Takes immutable column snapshots; absent columns beyond world limits are open sky.
    pub fn from_columns(
        mut columns: impl FnMut(IVec2) -> Option<Arc<SkyHeights>>,
    ) -> Self {
        Self(std::array::from_fn(|i| {
            columns(IVec2::new((i % 3) as i32 - 1, (i / 3) as i32 - 1))
        }))
    }

    /// Upper bound on how much farther an edited cell can redirect daylight, ignoring intervening walls.
    pub fn scatter_reach(&self, ray: IVec2, y: i32) -> Option<i32> {
        let radius = i32::from(BlockDef::MAX_LIGHT) - 1;
        let mut distance = (self.height(ray) - y).clamp(0, radius + 1);
        if distance != 0 {
            for dz in -radius..=radius {
                if dz.abs() >= distance {
                    continue;
                }
                let span = radius - dz.abs();
                for dx in -span..=span {
                    let horizontal = dx.abs() + dz.abs();
                    if horizontal < distance {
                        let above =
                            (self.height(ray + IVec2::new(dx, dz)) - y).max(0);
                        distance = distance.min(horizontal + above);
                    }
                }
            }
        }
        (distance <= radius).then_some(radius - distance)
    }

    /// Lowest and highest direct-sky thresholds among all nine columns.
    pub fn bounds(&self) -> [i32; 2] {
        self.0
            .iter()
            .fold([i32::MAX, i32::MIN], |[lo, hi], column| {
                let [min, max] = column
                    .as_ref()
                    .map_or([SkyHeights::BOTTOM as i16; 2], |c| c.bounds);
                [lo.min(i32::from(min)), hi.max(i32::from(max))]
            })
    }

    /// Copies a contiguous horizontal strip, looking up each intersected column only once.
    #[expect(
        clippy::indexing_slicing,
        reason = "each run ends at its column boundary"
    )]
    pub fn copy_row(&self, start: IVec2, mut target: &mut [i16]) {
        let (pos, local) =
            ChunkPos::from_world(IVec3::new(start.x, 0, start.y));
        let mut cx = pos.0.x;
        let mut x = local.as_ivec3().x.cast_unsigned() as usize;
        let row = local.index() - x;
        while !target.is_empty() {
            let len = target.len().min(Chunk::SIZE as usize - x);
            let (out, rest) = target.split_at_mut(len);
            if (-1..=1).contains(&cx)
                && (-1..=1).contains(&pos.0.z)
                && let Some(column) = &self.0
                    [((pos.0.z + 1) * 3 + cx + 1).cast_unsigned() as usize]
            {
                out.copy_from_slice(&column.heights[row + x..row + x + len]);
            } else {
                out.fill(SkyHeights::BOTTOM as i16);
            }
            target = rest;
            cx += 1;
            x = 0;
        }
    }

    /// Samples an absolute height using coordinates relative to the center chunk's horizontal origin.
    #[inline]
    pub fn height(&self, xz: IVec2) -> i32 {
        let (pos, local) = ChunkPos::from_world(IVec3::new(xz.x, 0, xz.y));
        if !(-1..=1).contains(&pos.0.x) || !(-1..=1).contains(&pos.0.z) {
            return SkyHeights::BOTTOM;
        }
        let index = ((pos.0.z + 1) * 3 + pos.0.x + 1).cast_unsigned() as usize;
        self.0
            .get(index)
            .and_then(Option::as_ref)
            .map_or(SkyHeights::BOTTOM, |c| c.height(local))
    }
}
