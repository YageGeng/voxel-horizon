//! Chooses which chunks to load next, nearest first.

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap};

use bevy::prelude::*;
use voxel_chunk::ChunkPos;

use crate::components::AnchorEye;
use crate::{ChunkMap, StreamingConfig, StreamingStats};

/// Priority of the closest mesh needing this column, then proximity to the eye.
type LoadPriority = (u64, u64);

/// Load queue for the union of the active streaming anchors.
#[derive(Debug, Default, Resource)]
pub struct ChunkPlanner {
    /// Anchor chunks in stable coordinate order.
    pub(crate) anchors: Vec<ChunkPos>,
    /// Missing chunks ordered by the nearest mesh they can unblock.
    pub(crate) queue: BinaryHeap<Reverse<(LoadPriority, [i32; 3])>>,
}

impl ChunkPlanner {
    /// First anchor in coordinate order, for consumers that need one reference point.
    #[must_use]
    pub fn primary_anchor(&self) -> Option<ChunkPos> {
        self.anchors.first().copied()
    }

    /// Whether a chunk lies inside any anchor's horizontal streaming radius.
    #[must_use]
    pub fn within_any(&self, pos: ChunkPos, radius: f32) -> bool {
        self.anchors.iter().any(|a| {
            // Old chunks can be at the opposite world edge after a teleport.
            let dx = pos.0.x.abs_diff(a.0.x) as f32;
            let dz = pos.0.z.abs_diff(a.0.z) as f32;
            dx * dx + dz * dz <= radius * radius
        })
    }

    /// Data radius for a meshed radius `radius`: every neighbour of a chunk
    /// within `radius` lies within `radius + sqrt(2)`, so `+ 1.5` loads all
    /// the neighbours meshing needs.
    pub(crate) fn data_radius(radius: i32) -> f32 {
        radius as f32 + 1.5
    }

    /// Every in-world chunk whose column lies within `radius` chunks
    /// (horizontally) of `anchor`.
    pub fn area(
        anchor: ChunkPos,
        radius: f32,
    ) -> impl Iterator<Item = ChunkPos> {
        let reach = radius.ceil() as i32;
        (-reach..=reach)
            .flat_map(move |dx| (-reach..=reach).map(move |dz| (dx, dz)))
            .filter(move |(dx, dz)| {
                ((dx * dx + dz * dz) as f32) <= radius * radius
            })
            .flat_map(move |(dx, dz)| {
                (ChunkPos::MIN_Y..ChunkPos::MAX_Y).map(move |y| {
                    ChunkPos(IVec3::new(anchor.0.x + dx, y, anchor.0.z + dz))
                })
            })
            .filter(|pos| pos.in_world())
    }

    /// Ranks a chunk by the closest mesh it can unblock, then by collision-data distance.
    fn priority(pos: ChunkPos, anchor: ChunkPos) -> LoadPriority {
        // A mesh needs every layer in its 3×3 column neighborhood.
        let dx = u64::from(pos.0.x.abs_diff(anchor.0.x).saturating_sub(1));
        let dz = u64::from(pos.0.z.abs_diff(anchor.0.z).saturating_sub(1));
        (dx * dx + dz * dz, pos.distance_sq(anchor))
    }

    /// Queues each missing chunk once at its best priority across all covering anchors.
    fn replan(&mut self, anchors: &[ChunkPos], radius: i32, map: &ChunkMap) {
        if let [anchor] = anchors {
            // A single area contains unique positions, so build the heap directly.
            self.queue = Self::area(*anchor, Self::data_radius(radius))
                .filter(|pos| !map.0.contains_key(pos))
                .map(|pos| {
                    Reverse((Self::priority(pos, *anchor), pos.0.to_array()))
                })
                .collect();
        } else if anchors.is_empty() {
            self.queue.clear();
        } else {
            let mut priorities: HashMap<_, LoadPriority> = HashMap::new();
            for &anchor in anchors {
                for pos in Self::area(anchor, Self::data_radius(radius))
                    .filter(|pos| !map.0.contains_key(pos))
                {
                    let priority = Self::priority(pos, anchor);
                    priorities
                        .entry(pos)
                        .and_modify(|best| *best = (*best).min(priority))
                        .or_insert(priority);
                }
            }
            self.queue = priorities
                .into_iter()
                .map(|(pos, priority)| Reverse((priority, pos.0.to_array())))
                .collect();
        }
        self.anchors.clear();
        self.anchors.extend_from_slice(anchors);
    }

    /// Rebuilds the load queue when the anchor set or the radius changes.
    pub(crate) fn plan(
        anchor: AnchorEye<'_, '_>,
        map: Res<'_, ChunkMap>,
        config: Res<'_, StreamingConfig>,
        mut planner: ResMut<'_, ChunkPlanner>,
        mut stats: ResMut<'_, StreamingStats>,
        mut anchors: Local<'_, Vec<ChunkPos>>,
    ) {
        anchor.collect_chunks(&mut anchors);
        if planner.anchors == *anchors && !config.is_changed() {
            return;
        }
        planner.replan(&anchors, config.radius, &map);
        tracing::debug!(
            "planned terrain around {} anchor chunks; {} chunks queued",
            planner.anchors.len(),
            planner.queue.len()
        );
        stats.queued = planner.queue.len();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Spawn and teleport dependencies must precede terrain outside the player's first mesh.
    #[test]
    fn first_loads_complete_the_anchor_neighborhood() {
        let mut planner = ChunkPlanner::default();
        for anchor in [IVec3::new(0, 2, 0), IVec3::new(-90, 7, 160)] {
            planner.replan(&[ChunkPos(anchor)], 12, &ChunkMap::default());
            for _ in 0..9 * voxel_chunk::SkyScan::LAYERS {
                let Reverse((_, xyz)) = planner.queue.pop().unwrap();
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
        planner.replan(&anchors, 2, &map);
        assert_eq!(planner.queue.len(), union.len());
        for anchor in anchors {
            assert_eq!(
                planner.queue.pop(),
                Some(Reverse(((0, 0), anchor.0.to_array())))
            );
        }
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
        let planner = ChunkPlanner {
            anchors: vec![anchor],
            ..Default::default()
        };
        assert!(!planner.within_any(old, 8.));
    }
}
