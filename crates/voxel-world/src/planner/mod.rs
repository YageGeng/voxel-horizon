//! Plan horizontal coverage, expanding a single nearest layer per column on demand.

use std::time::Instant;

use bevy::prelude::*;
use typed_builder::TypedBuilder;
use voxel_chunk::ChunkPos;

use crate::components::{AnchorEye, AnchorView};
use crate::{ChunkIndex, ChunkMap, StreamingConfig, StreamingStats};

mod budget;
mod queue;
use budget::WorkBudget;
use queue::LoadQueue;

impl AnchorView {
    /// Preserve the lighting halo even at radius zero. The world setting is an upper bound.
    fn reach(self, maximum: i32) -> f32 {
        ChunkPlanner::data_radius(
            self.radius.map_or(maximum, |r| maximum.min(i32::from(r))),
        )
    }

    /// Check the negotiated disk plus optional retention margin at widened precision.
    fn covers(self, key: IVec2, maximum: i32, margin: i32) -> bool {
        let dx = key.x.abs_diff(self.center.0.x) as f32;
        let dz = key.y.abs_diff(self.center.0.z) as f32;
        let reach = self.reach(maximum) + margin as f32;
        dx * dx + dz * dz <= reach * reach
    }
}

/// Load queue for the union of the active streaming anchors.
#[derive(Debug, Resource, TypedBuilder)]
#[builder(
    builder_method(vis = ""),
    builder_type(vis = ""),
    field_defaults(default)
)]
pub struct ChunkPlanner {
    /// Anchor chunks in stable coordinate order.
    #[builder(setter(skip))]
    pub(crate) anchors: Vec<AnchorView>,
    /// Keep the radius with the coverage it produced, including across world resets.
    radius: i32,
    #[builder(setter(skip))]
    queue: LoadQueue,
    /// Transient requests submitted by the server for the next dispatch.
    pub(crate) demand: Vec<(usize, IVec2)>,
    #[builder(setter(skip))]
    budget: WorkBudget,
}

impl Default for ChunkPlanner {
    /// Reset the schedule and work history together between worlds.
    fn default() -> Self {
        Self::builder().build()
    }
}

impl ChunkPlanner {
    /// Merge each player's ordered requests by rank so one player cannot monopolize generation.
    pub fn prioritize_columns(&mut self, keys: impl Iterator<Item = IVec2>) {
        self.demand.extend(keys.enumerate());
    }

    /// First anchor in coordinate order, for consumers that need one reference point.
    #[must_use]
    pub fn primary_anchor(&self) -> Option<ChunkPos> {
        self.anchors.first().map(|eye| eye.center)
    }

    /// Use the same per-eye footprint for retries, retirement and speculative admission.
    pub(crate) fn covers_column(&self, key: IVec2, margin: i32) -> bool {
        self.anchors
            .iter()
            .any(|eye| eye.covers(key, self.radius, margin))
    }

    /// Data radius for a meshed radius `radius`: every neighbour of a chunk
    /// within `radius` lies within `radius + sqrt(2)`, so `+ 1.5` loads all
    /// the neighbours meshing needs.
    pub fn data_radius(radius: i32) -> f32 {
        radius as f32 + 1.5
    }

    /// Visible spawn cells and their sky halo arrive before the rest of the negotiated view.
    pub fn spawn_radius(view_radius: u8) -> f32 {
        Self::data_radius(i32::from(view_radius.min(1)))
    }

    /// Every in-world chunk whose column lies within `radius` chunks
    /// (horizontally) of `anchor`.
    pub fn area(
        anchor: ChunkPos,
        radius: f32,
    ) -> impl Iterator<Item = ChunkPos> {
        Self::columns(anchor, radius).flat_map(|key| {
            (ChunkPos::MIN_Y..ChunkPos::MAX_Y)
                .map(move |y| ChunkPos(IVec3::new(key.x, y, key.y)))
        })
    }

    /// Use the same in-bounds circular interest for client requests and server generation.
    pub fn columns(
        anchor: ChunkPos,
        radius: f32,
    ) -> impl Iterator<Item = IVec2> {
        let reach = radius.ceil() as i32;
        (-reach..=reach)
            .flat_map(move |dx| (-reach..=reach).map(move |dz| (dx, dz)))
            .filter(move |(dx, dz)| {
                ((dx * dx + dz * dz) as f32) <= radius * radius
            })
            .map(move |(dx, dz)| anchor.0.xz() + IVec2::new(dx, dz))
            .filter(|key| ChunkPos(IVec3::new(key.x, 0, key.y)).in_world())
    }

    /// Carry unfinished stacks across movement. Only newly covered columns need a map lookup.
    fn replan(&mut self, anchors: &[AnchorView], radius: i32, map: &ChunkMap) {
        let resize = self.radius != radius;
        self.radius = radius;
        self.demand.clear();
        let queue = &mut self.queue;
        queue.nearest.clear();
        queue.count = 0;
        if resize {
            queue.missing.clear();
        }
        // Existing columns keep their layer masks even when the best anchor changes.
        for &anchor in anchors {
            if !resize
                && self.anchors.iter().any(|old| {
                    old.center.0.xz() == anchor.center.0.xz()
                        && old.reach(radius) >= anchor.reach(radius)
                })
            {
                continue;
            }
            for key in Self::columns(anchor.center, anchor.reach(radius)) {
                if !resize
                    && self
                        .anchors
                        .iter()
                        .any(|&old| old.covers(key, radius, 0))
                {
                    continue;
                }
                let missing = ChunkIndex::ALL & !map.0.layers(key);
                if missing != 0 {
                    queue.missing.insert(key, missing);
                }
            }
        }
        queue.missing.retain(|&key, mask| {
            if let Some(candidate) =
                LoadQueue::candidate(key, *mask, anchors, radius)
            {
                queue.nearest.push(candidate);
                queue.count += mask.count_ones() as usize;
                true
            } else {
                false
            }
        });
        self.anchors.clear();
        self.anchors.extend_from_slice(anchors);
    }

    /// Pop explicit requests first. The mask also rejects duplicates and stale out-of-view data.
    pub(crate) fn next(
        &mut self,
        requested: &mut impl Iterator<Item = ChunkPos>,
    ) -> Option<ChunkPos> {
        requested
            .find(|&pos| self.queue.claim(pos))
            .or_else(|| self.queue.pop(&self.anchors, self.radius))
    }

    /// Count outstanding layers rather than the much smaller heap of column heads.
    pub(crate) fn queued(&self) -> usize {
        self.queue.count
    }

    /// Bound actual work this tick without changing the configured hard limit.
    pub(crate) fn allowance(&self, maximum: usize) -> usize {
        self.budget.limit(maximum)
    }

    /// Measure actual main-thread streaming work, including deferred ECS updates, not worker time.
    pub(crate) fn finish(mut planner: ResMut<'_, Self>) {
        // Share the planner's timestamp without changing its adaptive budget boundary.
        let elapsed = planner.streaming_elapsed();
        planner.budget.observe(elapsed);
    }

    /// Measure from the start of planning to the caller's streaming boundary.
    pub fn streaming_elapsed(&self) -> std::time::Duration {
        self.budget.start.elapsed()
    }

    /// Update load priorities only when the anchor set or view distance changes.
    pub(crate) fn plan(
        anchor: AnchorEye<'_, '_>,
        map: Res<'_, ChunkMap>,
        config: Res<'_, StreamingConfig>,
        mut planner: ResMut<'_, ChunkPlanner>,
        mut stats: ResMut<'_, StreamingStats>,
        mut anchors: Local<'_, Vec<AnchorView>>,
    ) {
        planner.budget.start = Instant::now();
        anchor.collect_chunks(&mut anchors);
        if planner.anchors == *anchors && planner.radius == config.radius {
            return;
        }
        planner.replan(&anchors, config.radius, &map);
        stats.queued = planner.queued();
        tracing::debug!(
            "planned terrain around {} anchor chunks; {} chunks queued",
            planner.anchors.len(),
            stats.queued
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{collections::HashMap, time::Duration};

    /// Spawn and teleport dependencies must precede terrain outside the player's first mesh.
    #[test]
    fn first_loads_complete_the_anchor_neighborhood() {
        let mut planner = ChunkPlanner::default();
        for anchor in [IVec3::new(0, 2, 0), IVec3::new(-90, 7, 160)] {
            planner.replan(
                &[ChunkPos(anchor).into()],
                12,
                &ChunkMap::default(),
            );
            for _ in 0..9 * voxel_chunk::SkyScan::LAYERS {
                let xyz =
                    planner.next(&mut std::iter::empty()).unwrap().0.to_array();
                let delta = (IVec3::from_array(xyz) - anchor).xz().abs();
                assert!(delta.max_element() <= 1, "prematurely loaded {xyz:?}");
            }
        }
    }

    /// Overlapping circles contribute each missing chunk only once at its closest priority.
    #[test]
    fn overlapping_anchors_share_queued_chunks() {
        let mut planner = ChunkPlanner::default();
        let anchors = [ChunkPos(IVec3::ZERO), ChunkPos(IVec3::X * 3)];
        let map = ChunkMap::default();
        let reach = ChunkPlanner::data_radius(2);
        let union: std::collections::HashSet<_> = anchors
            .iter()
            .flat_map(|&anchor| ChunkPlanner::area(anchor, reach))
            .collect();
        planner.replan(&anchors.map(AnchorView::from), 2, &map);
        assert_eq!(planner.queued(), union.len());
        for anchor in anchors {
            assert_eq!(planner.next(&mut std::iter::empty()), Some(anchor));
        }
    }

    /// Compare incremental coverage and ordering with a full layer-by-layer reference.
    #[test]
    fn moving_and_resizing_preserves_every_missing_layer_in_priority_order() {
        let mut map = ChunkMap::default();
        let mut planner = ChunkPlanner::default();
        let low = ChunkPos(IVec3::new(-1, -10, 0));
        let high = ChunkPos(IVec3::new(-1, 120, 0));
        let side = ChunkPos(IVec3::new(2, 4, 1));
        let reach = ChunkPlanner::data_radius(2);
        for pos in ChunkPlanner::area(low, reach).step_by(7) {
            map.0.insert(pos, Entity::PLACEHOLDER);
        }
        planner.replan(&[low, side].map(AnchorView::from), 2, &map);
        let demand = ChunkPos(IVec3::new(0, 19, 0));
        map.0.remove(&demand);
        // Explicit demand may arrive from two players for the same stack.
        planner.replan(&[low, side].map(AnchorView::from), 1, &map);
        let mut requests =
            [demand, demand, ChunkPos(IVec3::splat(200))].into_iter();
        assert_eq!(planner.next(&mut requests), Some(demand));
        map.0.insert(demand, Entity::PLACEHOLDER);
        for _ in 0..130 {
            let next = planner.next(&mut requests).unwrap();
            assert!(map.0.insert(next, Entity::PLACEHOLDER).is_none());
        }
        planner.replan(&[side, high].map(AnchorView::from), 1, &map);
        planner.replan(&[low, high, side].map(AnchorView::from), 2, &map);
        let anchors = [low, high, ChunkPos(IVec3::new(1, 5, -1))];
        planner.replan(&anchors.map(AnchorView::from), 2, &map);
        let mut reference = HashMap::new();
        for anchor in anchors {
            for pos in ChunkPlanner::area(anchor, reach) {
                if !map.0.contains_key(&pos) {
                    let dx = u64::from(
                        pos.0.x.abs_diff(anchor.0.x).saturating_sub(1),
                    );
                    let dz = u64::from(
                        pos.0.z.abs_diff(anchor.0.z).saturating_sub(1),
                    );
                    let rank = (dx * dx + dz * dz, pos.distance_sq(anchor));
                    let best =
                        reference.entry(pos.0.to_array()).or_insert(rank);
                    *best = rank.min(*best);
                }
            }
        }
        let mut expected: Vec<_> = reference.into_iter().collect();
        expected.sort_unstable_by_key(|&(xyz, rank)| (rank, xyz));
        assert_eq!(planner.queued(), expected.len());
        for (xyz, _) in expected {
            assert_eq!(
                planner.next(&mut requests),
                Some(ChunkPos(IVec3::from_array(xyz)))
            );
        }
        assert_eq!(planner.queued(), 0);
        assert_eq!(planner.next(&mut requests), None);
    }

    /// Slow passes back off, quiet passes recover, and a small nonzero pool never stalls.
    #[test]
    fn streaming_budget_respects_hard_caps_and_recovers() {
        let mut budget = WorkBudget::default();
        budget.observe(Duration::from_millis(12));
        assert_eq!(budget.limit(348), 174);
        budget.observe(Duration::from_millis(9));
        assert_eq!(budget.limit(348), 174);
        for _ in 0..16 {
            budget.observe(Duration::from_millis(25));
            assert_eq!(budget.limit(1), 1);
            assert_eq!(budget.limit(0), 0);
        }
        assert_eq!(budget.limit(348), 44);
        for _ in 0..16 {
            budget.observe(Duration::from_millis(3));
        }
        assert_eq!(budget.limit(348), 348);
    }

    /// A radius-one circle has only three representable columns at each world corner.
    #[test]
    fn loading_area_stops_at_horizontal_world_edges() {
        let layers = (ChunkPos::MAX_Y - ChunkPos::MIN_Y) as usize;
        for edge in [i32::MIN, i32::MAX] {
            let (anchor, _) = ChunkPos::from_world(IVec3::new(edge, 0, edge));
            assert_eq!(ChunkPlanner::area(anchor, 1.).count(), 3 * layers);
        }
    }

    /// Teleporting across the world evicts the old chunks from the streaming radius.
    #[test]
    fn distant_chunks_leave_the_radius_after_an_edge_to_edge_teleport() {
        let (old, _) = ChunkPos::from_world(IVec3::new(i32::MIN, 0, i32::MIN));
        let (anchor, _) =
            ChunkPos::from_world(IVec3::new(i32::MAX, 0, i32::MAX));
        let mut planner = ChunkPlanner::default();
        planner.replan(&[anchor.into()], 8, &ChunkMap::default());
        assert!(!planner.covers_column(old.0.xz(), 0));
    }
}
