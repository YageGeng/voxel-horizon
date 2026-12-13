//! Immutable appearance planes with compact random access and copy-on-write edits.
use super::{CellVisual, Chunk};
use std::sync::Arc;

/// Rank within one 64-cell mask gives the compact index without searching the entire slice.
#[derive(Clone, Debug)]
struct Group {
    mask: u64,
    start: u16,
}

/// An absent group table denotes a dense plane. Unpainted chunks allocate neither array.
#[derive(Clone, Debug)]
pub struct VisualStorage {
    values: Box<[CellVisual]>,
    groups: Option<Box<[Group]>>,
    painted: usize,
}

impl VisualStorage {
    /// Keep the original allocation when a mask table would be larger than the saved cells.
    pub(super) fn compact(
        plane: Box<[CellVisual; Chunk::VOLUME]>,
    ) -> Option<Arc<Self>> {
        let painted = plane.iter().filter(|v| **v != CellVisual::Plain).count();
        if painted == 0 {
            return None;
        }
        let cost = Chunk::VOLUME / 64 * size_of::<Group>()
            + painted * size_of::<CellVisual>();
        let (values, groups) = if cost < size_of_val(&*plane) {
            let mut data = Vec::with_capacity(painted);
            let groups = plane
                .as_chunks::<64>()
                .0
                .iter()
                .map(|cells| {
                    let start = data.len() as u16;
                    let mut mask = 0;
                    for (offset, &cell) in cells.iter().enumerate() {
                        if cell != CellVisual::Plain {
                            mask |= 1u64 << offset;
                            data.push(cell);
                        }
                    }
                    Group { mask, start }
                })
                .collect();
            (data.into_boxed_slice(), Some(groups))
        } else {
            let dense: Box<[CellVisual]> = plane;
            (dense, None)
        };
        Some(Arc::new(Self {
            values,
            groups,
            painted,
        }))
    }

    /// Map a cell to its stored slot. Missing mask bits represent plain material.
    #[inline]
    fn slot(&self, index: usize) -> Option<usize> {
        let Some(groups) = &self.groups else {
            return Some(index);
        };
        let group = groups.get(index / 64)?;
        let bit = 1u64 << (index % 64);
        (group.mask & bit != 0).then(|| {
            usize::from(group.start)
                + (group.mask & (bit - 1)).count_ones() as usize
        })
    }

    /// Read a logical cell without expanding the chunk in the mesh worker.
    #[inline]
    pub fn get(&self, index: usize) -> Option<&CellVisual> {
        if index >= Chunk::VOLUME {
            return None;
        }
        match self.slot(index) {
            Some(slot) => self.values.get(slot),
            None => Some(&CellVisual::Plain),
        }
    }

    /// Stream the original logical layout to both versioned codecs.
    pub fn iter(&self) -> impl ExactSizeIterator<Item = &CellVisual> {
        (0..Chunk::VOLUME).map(|i| &self[i])
    }

    /// Count heap payload for memory diagnostics, excluding allocator and reference headers.
    pub fn storage_bytes(&self) -> usize {
        size_of_val(&*self.values)
            + self.groups.as_deref().map_or(0, size_of_val)
    }

    /// Clear an existing pigment without shifting later slots or copying on a plain-cell edit.
    pub(super) fn clear(plane: &mut Option<Arc<Self>>, index: usize) {
        let Some(storage) = plane else { return };
        let Some(slot) = storage.slot(index) else {
            return;
        };
        if storage.values.get(slot) == Some(&CellVisual::Plain) {
            return;
        }
        if storage.painted == 1 {
            *plane = None;
        } else {
            let data = Arc::make_mut(storage);
            if let Some(value) = data.values.get_mut(slot) {
                *value = CellVisual::Plain;
                data.painted -= 1;
            }
        }
    }
}

impl std::ops::Index<usize> for VisualStorage {
    type Output = CellVisual;
    /// Index in the original chunk order for callers with a bounded local coordinate.
    fn index(&self, index: usize) -> &CellVisual {
        self.get(index).expect("appearance index outside chunk")
    }
}

impl PartialEq for VisualStorage {
    /// Edited holes and freshly packed data can have different physical indices.
    fn eq(&self, other: &Self) -> bool {
        self.painted == other.painted && self.iter().eq(other.iter())
    }
}
impl Eq for VisualStorage {}

#[cfg(test)]
mod tests {
    use super::*;
    /// Exercise both sides of mask boundaries, copy on write and the last-color transition.
    #[test]
    fn sparse_edits_preserve_other_instances_and_drop_the_last_plane() {
        let mut cells = Box::new([CellVisual::Plain; Chunk::VOLUME]);
        let indices = [0, 63, 64, 127, Chunk::VOLUME - 1];
        for i in indices {
            cells[i] = CellVisual::Pigment([7, 31, 200]);
        }
        let mut plane = VisualStorage::compact(cells.clone());
        let original = Arc::clone(plane.as_ref().unwrap());
        assert!(original.iter().eq(cells.iter()));
        assert!(original.storage_bytes() < 10000);
        VisualStorage::clear(&mut plane, 1);
        assert!(Arc::ptr_eq(plane.as_ref().unwrap(), &original));
        for i in indices {
            VisualStorage::clear(&mut plane, i);
        }
        assert!(plane.is_none());
        assert!(original.iter().eq(cells.iter()));
        cells.fill(CellVisual::Pigment([1, 2, 3]));
        let dense = VisualStorage::compact(cells.clone()).unwrap();
        assert_eq!(dense.storage_bytes(), size_of_val(&*cells));
        assert!(dense.iter().eq(cells.iter()));
    }
}
