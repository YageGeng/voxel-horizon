//! Per-layer terrain geometry and its draw decision for one streaming view.
use bevy::{camera::primitives::Aabb, prelude::*};
use voxel_chunk::{Chunk, ChunkPos};
use voxel_render::{FaceDirections, FaceRanges, IndexRuns, TerrainFaces};

use super::{SectionGraph, ViewReach};

/// One layer of a chunk, tracked independently so mixed-layer meshes are counted accurately.
#[derive(Component, typed_builder::TypedBuilder)]
pub(crate) struct TerrainSlice {
    pub(crate) pos: ChunkPos,
    pub(crate) triangles: usize,
    /// Present on opaque and cutout meshes. Blended layers always draw in full.
    #[builder(default)]
    pub(crate) directional: Option<DirectionalFaces>,
}

/// Optional directional metadata belonging to one opaque or cutout mesh.
#[derive(Debug, Default)]
pub(crate) struct DirectionalFaces {
    pub(super) directions: Option<FaceDirections>,
    pub(crate) ranges: Option<FaceRanges>,
}

impl From<&TerrainFaces> for DirectionalFaces {
    /// Keeps whole-mesh and per-range rejection data from the same worker mesh.
    fn from(terrain: &TerrainFaces) -> Self {
        Self {
            directions: terrain.primary_directions,
            ranges: terrain.ranges,
        }
    }
}

/// Camera-local inputs shared by all terrain slices in the frustum list.
#[derive(typed_builder::TypedBuilder)]
pub(super) struct SliceView<'a> {
    graph: &'a SectionGraph,
    /// An unknown or opaque eye cell disables both connectivity and directional rejection.
    #[builder(default)]
    reach: Option<&'a mut ViewReach>,
    /// Only views with directional culling enabled need local face-plane comparisons.
    #[builder(default)]
    face_eye: Option<Vec3>,
    partial: bool,
}

/// The same geometry selection drives camera visibility, triangle counts and submission.
pub(super) enum SliceDraw {
    Hidden,
    Full,
    Partial(IndexRuns),
}

impl TerrainSlice {
    /// Selects the visible geometry using section connectivity first, then face directions.
    pub(super) fn draw(
        &self,
        bounds: Option<&Aabb>,
        view: &mut SliceView<'_>,
    ) -> SliceDraw {
        let Some(reach) = view.reach.as_deref_mut() else {
            return SliceDraw::Full;
        };
        let Some(bounds) = bounds else {
            return SliceDraw::Full;
        };
        let min = bounds.center - bounds.half_extents;
        let max = bounds.center + bounds.half_extents;
        // An unreachable section can still contain geometry protruding into a visible neighbor.
        if !reach.visible(self.pos, view.graph)
            && min.min_element() >= 0.
            && max.max_element() <= Chunk::SIZE as f32
        {
            return SliceDraw::Hidden;
        }
        let (Some(faces), Some(eye)) = (&self.directional, view.face_eye)
        else {
            return SliceDraw::Full;
        };
        let ranges = faces.ranges.as_ref().filter(|_| view.partial);
        if faces.directions.is_none() && ranges.is_none() {
            return SliceDraw::Full;
        }
        let hidden = FaceDirections::behind(
            eye - self.pos.origin().as_vec3(),
            min.into(),
            max.into(),
        );
        if faces.directions.is_some_and(|d| hidden.hides(d)) {
            return SliceDraw::Hidden;
        }
        let Some(ranges) = ranges else {
            return SliceDraw::Full;
        };
        let runs = ranges.visible(hidden);
        // Adjacent ranges are coalesced, so a full draw is recognizable from its first run.
        let first = runs.iter().next();
        match first {
            None => SliceDraw::Hidden,
            Some(range) if range.len() / 3 == self.triangles => SliceDraw::Full,
            Some(_) => SliceDraw::Partial(runs),
        }
    }
}
