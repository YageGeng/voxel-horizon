//! Published translucent geometry and index updates for its Bevy mesh.
use super::{CheckTranslucentOrder, SortWorkspace};
use bevy::{asset::AssetMut, mesh::Indices, prelude::*};
use voxel_mesh::MeshBuffers;

/// CPU copy of the translucent indices and quad centres, for re-sorting;
/// present only on chunks meshed within [`super::SortTask`]'s range.
#[derive(Clone, Component, Debug)]
#[require(SortWorkspace, CheckTranslucentOrder)]
pub struct TranslucentQuads(pub MeshBuffers);

impl TranslucentQuads {
    /// Finds the smallest contiguous write covering every change in the asset's current index buffer.
    fn changed_span<I: Copy + Into<u32>>(
        &self,
        current: &[I],
    ) -> Option<std::ops::Range<usize>> {
        let next = &self.0.indices;
        if current.len() != next.len() {
            return Some(0..next.len());
        }
        let mut pairs = current
            .iter()
            .copied()
            .map(Into::into)
            .zip(next.iter().copied());
        let first = pairs.position(|(a, b)| a != b)?;
        let unchanged_tail = pairs.rev().take_while(|(a, b)| a == b).count();
        Some(first..next.len() - unchanged_tail)
    }

    /// Updates only the changed index span, preserving the asset allocation and its index width.
    #[expect(
        clippy::indexing_slicing,
        reason = "both buffers have the new length before the differing span is indexed"
    )]
    pub(super) fn write_indices(&self, mut mesh: AssetMut<'_, Mesh>) {
        let next = &self.0.indices;
        let span = match mesh.indices() {
            Some(Indices::U16(indices)) => self.changed_span(indices),
            Some(Indices::U32(indices)) => self.changed_span(indices),
            None => Some(0..next.len()),
        };
        let Some(span) = span else {
            return;
        };
        // Taking a mutable asset reference marks it for GPU upload, even if no bytes are changed.
        let changed = &next[span.clone()];
        match mesh.indices_mut() {
            Some(Indices::U16(indices)) => {
                indices.resize(next.len(), 0);
                for (dst, src) in indices[span].iter_mut().zip(changed) {
                    *dst = *src as u16;
                }
            },
            Some(Indices::U32(indices)) => {
                indices.resize(next.len(), 0);
                indices[span].copy_from_slice(changed);
            },
            None => mesh.insert_indices(Indices::U32(next.clone())),
        }
    }
}
