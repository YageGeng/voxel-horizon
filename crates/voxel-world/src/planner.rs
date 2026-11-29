//! Chooses which chunks to load next, nearest first.

use std::cmp::Reverse;
use std::collections::BinaryHeap;

use bevy::prelude::*;
use voxel_chunk::{Chunk, ChunkPos};

use crate::{ChunkMap, StreamingAnchor, StreamingConfig, StreamingStats};

/// Load queue around the current anchor chunk.
#[derive(Debug, Default, Resource)]
pub struct ChunkPlanner {
    /// Chunk the queue was built for.
    pub(crate) anchor: Option<ChunkPos>,
    /// Missing chunks keyed by squared distance, nearest first.
    pub(crate) queue: BinaryHeap<Reverse<(i32, [i32; 3])>>,
}

impl ChunkPlanner {
    /// Whether `pos` lies inside the horizontal circle of `radius`
    /// chunks around the anchor.
    pub(crate) fn within(&self, pos: ChunkPos, radius: f32) -> bool {
        self.anchor.is_some_and(|a| {
            let (dx, dz) = (pos.0.x - a.0.x, pos.0.z - a.0.z);
            ((dx * dx + dz * dz) as f32) <= radius * radius
        })
    }
}

impl ChunkPlanner {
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
    }

    /// Rebuilds the queue around `anchor` from the chunks of the data
    /// radius that `map` does not hold yet, nearest first.
    fn replan(&mut self, anchor: ChunkPos, radius: i32, map: &ChunkMap) {
        self.queue = Self::area(anchor, Self::data_radius(radius))
            .filter(|pos| !map.0.contains_key(pos))
            .map(|pos| Reverse((pos.distance_sq(anchor), pos.0.to_array())))
            .collect();
        self.anchor = Some(anchor);
    }

    /// Chunk containing the anchor, if one exists.
    pub(crate) fn anchor_of(
        anchors: &Query<'_, '_, &GlobalTransform, With<StreamingAnchor>>,
    ) -> Option<ChunkPos> {
        let translation = anchors.iter().next()?.translation();
        let cell = translation.floor().as_ivec3();
        Some(ChunkPos(cell.div_euclid(IVec3::splat(Chunk::SIZE))))
    }

    /// Rebuilds the load queue whenever the anchor enters another chunk.
    pub(crate) fn plan(
        anchors: Query<'_, '_, &GlobalTransform, With<StreamingAnchor>>,
        map: Res<'_, ChunkMap>,
        config: Res<'_, StreamingConfig>,
        mut planner: ResMut<'_, ChunkPlanner>,
        mut stats: ResMut<'_, StreamingStats>,
    ) {
        let Some(anchor) = Self::anchor_of(&anchors) else {
            return;
        };
        if planner.anchor == Some(anchor) {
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
