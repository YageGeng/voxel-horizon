//! Sparse, copy-on-write aquatic attachments in local index order.
use super::{CellVisual, Chunk};
use crate::LocalPos;
use std::sync::Arc;
use voxel_block::BlockId;

/// The sorted list is also the traversal order for meshing, saves and replication.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VisualStorage(Vec<(u16, BlockId)>);

impl FromIterator<(LocalPos, BlockId)> for VisualStorage {
    /// Generated columns arrive in horizontal order. Sort just the occupied slots.
    fn from_iter<T: IntoIterator<Item = (LocalPos, BlockId)>>(iter: T) -> Self {
        let mut values: Vec<_> = iter
            .into_iter()
            .filter(|(_, id)| *id != BlockId::AIR)
            .map(|(pos, id)| (pos.index() as u16, id))
            .collect();
        values.sort_unstable_by_key(|e| e.0);
        values.dedup_by_key(|e| e.0);
        Self(values)
    }
}

impl VisualStorage {
    /// Accept an existing dense import without retaining an empty volume.
    pub(super) fn compact(
        plane: Box<[CellVisual; Chunk::VOLUME]>,
    ) -> Option<Arc<Self>> {
        let entries = plane
            .iter()
            .copied()
            .enumerate()
            .filter_map(|(i, v)| match v {
                CellVisual::Submerged(id) if id != BlockId::AIR => {
                    Some((i as u16, id))
                },
                _ => None,
            })
            .collect::<Vec<_>>();
        (!entries.is_empty()).then(|| Arc::new(Self(entries)))
    }

    /// Iterate only live decorations, never a chunk-sized run of empty slots.
    pub fn entries(
        &self,
    ) -> impl ExactSizeIterator<Item = (u16, BlockId)> + '_ {
        self.0.iter().copied()
    }

    /// Append a bounded count followed by ordered local index and species pairs.
    pub fn encode(&self, output: &mut Vec<u8>) {
        output.reserve(2 + self.0.len() * 4);
        output.extend_from_slice(&(self.0.len() as u16).to_le_bytes());
        for (index, id) in self.entries() {
            output.extend_from_slice(&index.to_le_bytes());
            output.extend_from_slice(&id.0.to_le_bytes());
        }
    }

    /// Validate the complete sparse section before publishing it. Saves may
    /// resolve removed species to air while the wire rejects unknown IDs.
    pub fn decode(
        input: &mut &[u8],
        resolve: impl Fn(u16) -> Option<BlockId>,
    ) -> Result<Self, &'static str> {
        let (count, bytes) = input
            .split_first_chunk::<2>()
            .ok_or("missing overlay count")?;
        let count = usize::from(u16::from_le_bytes(*count));
        if !(1..=Chunk::VOLUME).contains(&count) {
            return Err("invalid overlay count");
        }
        let (rows, tail) = bytes
            .split_at_checked(count * 4)
            .ok_or("truncated overlay data")?;
        let mut entries = Vec::with_capacity(count);
        let mut last = None;
        for &[lo, hi, a, b] in rows.as_chunks::<4>().0 {
            let index = u16::from_le_bytes([lo, hi]);
            if usize::from(index) >= Chunk::VOLUME
                || last.is_some_and(|value| value >= index)
            {
                return Err("invalid overlay index");
            }
            last = Some(index);
            let id = resolve(u16::from_le_bytes([a, b]))
                .ok_or("unknown underwater sprite")?;
            if id != BlockId::AIR {
                entries.push((index, id));
            }
        }
        *input = tail;
        Ok(Self(entries))
    }

    /// Lookup for support checks. Only occupied slots carry a state ID.
    pub fn at(&self, pos: LocalPos) -> Option<BlockId> {
        let slot = self
            .0
            .binary_search_by_key(&(pos.index() as u16), |row| row.0)
            .ok()?;
        self.0.get(slot).map(|row| row.1)
    }

    /// Report the allocated slot capacity, including space left by previous removals.
    pub fn storage_bytes(&self) -> usize {
        self.0.capacity() * size_of::<(u16, BlockId)>()
    }

    /// Remove only the requested sprite and release the last empty list.
    pub(super) fn clear(plane: &mut Option<Arc<Self>>, index: usize) {
        let Some(storage) = plane else { return };
        let Ok(slot) =
            storage.0.binary_search_by_key(&(index as u16), |row| row.0)
        else {
            return;
        };
        if storage.0.len() == 1 {
            *plane = None;
        } else {
            Arc::make_mut(storage).0.remove(slot);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use voxel_block::BlockId;

    /// Exercise both sides of row boundaries, copy on write and the last-overlay transition.
    #[test]
    fn sparse_edits_preserve_other_instances_and_drop_the_last_plane() {
        let mut cells = Box::new([CellVisual::Plain; Chunk::VOLUME]);
        let indices = [0, 63, 64, 127, Chunk::VOLUME - 1];
        for i in indices {
            cells[i] = CellVisual::Submerged(BlockId(12));
        }
        let mut plane = VisualStorage::compact(cells.clone());
        let original = Arc::clone(plane.as_ref().unwrap());
        assert!(cells.iter().enumerate().all(|(i, v)| {
            original
                .at(LocalPos::from_index(i).unwrap())
                .map(CellVisual::Submerged)
                .unwrap_or_default()
                == *v
        }));
        assert!(original.storage_bytes() < 10000);
        VisualStorage::clear(&mut plane, 1);
        assert!(Arc::ptr_eq(plane.as_ref().unwrap(), &original));
        for i in indices {
            VisualStorage::clear(&mut plane, i);
        }
        assert!(plane.is_none());
        assert!(cells.iter().enumerate().all(|(i, v)| {
            original
                .at(LocalPos::from_index(i).unwrap())
                .map(CellVisual::Submerged)
                .unwrap_or_default()
                == *v
        }));
        cells.fill(CellVisual::Submerged(BlockId(7)));
        let dense = VisualStorage::compact(cells.clone()).unwrap();
        assert_eq!(dense.storage_bytes(), size_of_val(&*cells));
        assert!(cells.iter().enumerate().all(|(i, v)| {
            dense
                .at(LocalPos::from_index(i).unwrap())
                .map(CellVisual::Submerged)
                .unwrap_or_default()
                == *v
        }));
    }
}
