//! Resolves one gameplay event into the parameters shared by GPU spawning and light-field demand.
use bevy::{math::DVec3, prelude::*};
use typed_builder::TypedBuilder;
use voxel_block::{Aabb, BlockId, BlockRegistry};

use super::{MiningDebris, effect::Scatter};

/// A block outline is resolved once. Its integer world origin stays exact up to the GPU transform.
#[derive(TypedBuilder)]
pub(super) struct Burst {
    pub(super) kind: Scatter,
    pub(super) state: BlockId,
    pub(super) origin: DVec3,
    pub(super) direction: Vec3,
    pub(super) extent: Vec3,
}

impl Burst {
    /// Converts a removed block's selection or a struck point into world-space launch parameters.
    pub(super) fn new(event: MiningDebris, registry: &BlockRegistry) -> Self {
        let (kind, state, origin, direction, extent) = match event {
            MiningDebris::Hit { state, point, face } => (
                Scatter::Hit,
                state,
                point.as_dvec3(),
                face.normal().as_vec3(),
                Vec3::ZERO,
            ),
            MiningDebris::Chips { state, point, away } => {
                (Scatter::Chips, state, point.as_dvec3(), away, Vec3::ZERO)
            },
            MiningDebris::Break { state, cell } => {
                let bounds = registry
                    .state(state)
                    .selection
                    .iter()
                    .copied()
                    .reduce(|a, b| a.union(&b))
                    .unwrap_or(Aabb::FULL);
                (
                    Scatter::Break,
                    state,
                    cell.as_dvec3() + bounds.min.as_dvec3(),
                    Vec3::ZERO,
                    bounds.max - bounds.min,
                )
            },
        };
        Self::builder()
            .kind(kind)
            .state(state)
            .origin(origin)
            .direction(direction)
            .extent(extent)
            .build()
    }
}
