//! Sparse, copy-on-write aquatic attachments in local index order.
use super::Chunk;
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

    /// Require ordered, occupied slots for both disk and network snapshots.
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
                .filter(|&id| id != BlockId::AIR)
                .ok_or("unknown underwater sprite")?;
            entries.push((index, id));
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

    /// Insert one occupied slot in save order. Replaying an identical write
    /// must not allocate or duplicate a plant shared with a mesh snapshot.
    pub(super) fn insert(
        plane: &mut Option<Arc<Self>>,
        pos: LocalPos,
        id: BlockId,
    ) {
        let index = pos.index() as u16;
        let storage = plane.get_or_insert_with(Arc::default);
        match storage.0.binary_search_by_key(&index, |row| row.0) {
            Ok(slot)
                if storage.0.get(slot).is_some_and(|&(_, old)| old == id) => {},
            Ok(slot) => {
                if let Some(entry) = Arc::make_mut(storage).0.get_mut(slot) {
                    entry.1 = id;
                }
            },
            Err(slot) => Arc::make_mut(storage).0.insert(slot, (index, id)),
        }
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

    /// A saved or replicated sprite must resolve to a real block.
    #[test]
    fn air_is_not_an_overlay() {
        let mut bytes = [1, 0, 3, 0, 4, 0].as_slice();
        VisualStorage::decode(&mut bytes, |_| Some(BlockId::AIR))
            .expect_err("air is not a sprite");
    }

    /// Exercise both sides of row boundaries, copy on write and the last-overlay transition.
    #[test]
    fn sparse_edits_preserve_other_instances_and_drop_the_last_plane() {
        let indices = [0, 63, 64, 127, Chunk::VOLUME - 1];
        let original =
            Arc::new(VisualStorage::from_iter(indices.map(|index| {
                (LocalPos::from_index(index).unwrap(), BlockId(12))
            })));
        let mut plane = Some(Arc::clone(&original));
        assert!(original.storage_bytes() < 10000);
        VisualStorage::clear(&mut plane, 1);
        assert!(Arc::ptr_eq(plane.as_ref().unwrap(), &original));
        for index in indices {
            VisualStorage::clear(&mut plane, index);
        }
        assert!(plane.is_none());
        for index in 0..Chunk::VOLUME {
            assert_eq!(
                original.at(LocalPos::from_index(index).unwrap()),
                indices.contains(&index).then_some(BlockId(12))
            );
        }
        let dense =
            VisualStorage::from_iter((0..Chunk::VOLUME).map(|index| {
                (LocalPos::from_index(index).unwrap(), BlockId(7))
            }));
        assert_eq!(
            dense.storage_bytes(),
            Chunk::VOLUME * size_of::<(u16, BlockId)>()
        );
        assert!(
            (0..Chunk::VOLUME)
                .all(|index| dense.at(LocalPos::from_index(index).unwrap())
                    == Some(BlockId(7)))
        );
    }
}
