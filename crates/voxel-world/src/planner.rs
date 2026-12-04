//! Chooses which chunks to load next, nearest first.

use std::cmp::Reverse;
use std::collections::BinaryHeap;

use bevy::prelude::*;
use voxel_chunk::{Chunk, ChunkPos};
use voxel_render::BiomeMap;

use crate::components::AnchorEye;
use crate::{ChunkMap, Generator, StreamingConfig, StreamingStats};

/// Priority of the closest mesh needing this column, then proximity to the eye.
type LoadPriority = (u64, u64);

/// Load queue around the current anchor chunk.
#[derive(Debug, Default, Resource)]
pub struct ChunkPlanner {
    /// Chunk the queue was built for.
    pub(crate) anchor: Option<ChunkPos>,
    /// Missing chunks ordered by the nearest mesh they can unblock.
    pub(crate) queue: BinaryHeap<Reverse<(LoadPriority, [i32; 3])>>,
}

impl ChunkPlanner {
    /// Whether `pos` lies inside the horizontal circle of `radius`
    /// chunks around the anchor.
    pub(crate) fn within(&self, pos: ChunkPos, radius: f32) -> bool {
        self.anchor.is_some_and(|a| {
            // Old chunks can be at the opposite world edge after a teleport.
            let dx = pos.0.x.abs_diff(a.0.x) as f32;
            let dz = pos.0.z.abs_diff(a.0.z) as f32;
            dx * dx + dz * dz <= radius * radius
        })
    }
}

impl ChunkPlanner {
    /// Moves the biome color map with the anchor chunk, so terrain loading around it finds
    /// its colors. Packs without biome colors leave the map empty and keep fixed tints.
    pub(crate) fn paint_biomes(
        planner: Res<'_, Self>,
        generator: Res<'_, Generator>,
        mut map: ResMut<'_, BiomeMap>,
        mut images: ResMut<'_, Assets<Image>>,
    ) {
        let terrain = &generator.0;
        let Some(anchor) = planner.anchor else {
            return;
        };
        if terrain.config().biome_colors.is_none() {
            return;
        }
        let center = anchor.origin().xz() + Chunk::SIZE / 2;
        map.follow(center, &mut images, |p| {
            terrain
                .biome_colors(p.x, p.y)
                .map_or([[u8::MAX; 3]; 3], Into::into)
        });
    }

    /// Data radius for a meshed radius `radius`: every neighbour of a chunk
    /// within `radius` lies within `radius + sqrt(2)`, so `+ 1.5` loads all
    /// the neighbours meshing needs.
    pub(crate) fn data_radius(radius: i32) -> f32 {
        radius as f32 + 1.5
    }

    /// Every in-world chunk whose column lies within `radius` chunks
    /// (horizontally) of `anchor`.
    pub(crate) fn area(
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

    /// Rebuilds the queue around `anchor` from the chunks of the data
    /// radius that `map` does not hold yet, nearest first.
    fn replan(&mut self, anchor: ChunkPos, radius: i32, map: &ChunkMap) {
        self.queue = Self::area(anchor, Self::data_radius(radius))
            .filter(|pos| !map.0.contains_key(pos))
            .map(|pos| {
                // Each mesh needs all layers of its 3×3 column neighborhood. Prefer
                // the closest dependent mesh, keeping nearby collision data first on ties.
                let dx =
                    u64::from(pos.0.x.abs_diff(anchor.0.x).saturating_sub(1));
                let dz =
                    u64::from(pos.0.z.abs_diff(anchor.0.z).saturating_sub(1));
                Reverse((
                    (dx * dx + dz * dz, pos.distance_sq(anchor)),
                    pos.0.to_array(),
                ))
            })
            .collect();
        self.anchor = Some(anchor);
    }

    /// Rebuilds the load queue whenever the anchor enters another chunk or the radius changes.
    pub(crate) fn plan(
        anchor: AnchorEye<'_, '_>,
        map: Res<'_, ChunkMap>,
        config: Res<'_, StreamingConfig>,
        mut planner: ResMut<'_, ChunkPlanner>,
        mut stats: ResMut<'_, StreamingStats>,
    ) {
        let Some(anchor) = anchor.chunk() else {
            return;
        };
        if planner.anchor == Some(anchor) && !config.is_changed() {
            return;
        }
        planner.replan(anchor, config.radius, &map);
        tracing::debug!(
            "anchor moved to chunk {:?}; {} chunks queued",
            anchor.0,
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
            planner.replan(ChunkPos(anchor), 12, &ChunkMap::default());
            for _ in 0..9 * voxel_chunk::SkyScan::LAYERS {
                let Reverse((_, xyz)) = planner.queue.pop().unwrap();
                let delta = (IVec3::from_array(xyz) - anchor).xz().abs();
                assert!(delta.max_element() <= 1, "prematurely loaded {xyz:?}");
            }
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
            anchor: Some(anchor),
            ..Default::default()
        };
        assert!(!planner.within(old, 8.));
    }
}
