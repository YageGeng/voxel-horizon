//! Chunk-local block states and their packed cell indices.

use voxel_block::BlockId;

use super::Chunk;

/// An unused entry can be reclaimed as soon as its last cell changes.
#[derive(Clone, Copy, Debug)]
struct Slot {
    id: BlockId,
    count: u16,
}

impl Slot {
    const VACANT: Self = Self {
        id: BlockId::AIR,
        count: 0,
    };
}

/// Packed cell indices and a state table exactly as wide as an index can address, so a
/// lookup needs no bounds check on the table. The sixteen-state table lives inline.
#[derive(Clone, Debug)]
enum Table {
    /// Two indices per byte into up to sixteen states.
    Nibble {
        slots: [Slot; 16],
        indices: Box<[u8; Chunk::VOLUME / 2]>,
    },
    /// One index per byte into up to 256 states.
    Byte {
        slots: Box<[Slot; 256]>,
        indices: Box<[u8; Chunk::VOLUME]>,
    },
}

#[expect(
    clippy::indexing_slicing,
    reason = "cell ranges are bounded by LocalPos, and groups by the chunk volume"
)]
impl Table {
    /// Every slot, live or vacant.
    fn slots(&self) -> &[Slot] {
        match self {
            Self::Nibble { slots, .. } => slots,
            Self::Byte { slots, .. } => slots.as_slice(),
        }
    }

    /// Every slot, live or vacant, for editing counts.
    fn slots_mut(&mut self) -> &mut [Slot] {
        match self {
            Self::Nibble { slots, .. } => slots,
            Self::Byte { slots, .. } => slots.as_mut_slice(),
        }
    }

    /// The live slot holding `id`, else the first vacant one; `None` when every slot holds
    /// another live state. The scan stops once it has passed all `live` slots and a hole.
    fn slot_for(&self, live: usize, id: BlockId) -> Option<usize> {
        let (mut seen, mut vacant) = (0, None);
        for (index, slot) in self.slots().iter().enumerate() {
            if slot.count == 0 {
                vacant = vacant.or(Some(index));
            } else if slot.id == id {
                return Some(index);
            } else {
                seen += 1;
            }
            if seen == live && vacant.is_some() {
                break;
            }
        }
        vacant
    }

    /// Switches four-bit indices to bytes, keeping every slot number, including holes from
    /// past edits. Byte tables stay as they are.
    fn widen(&mut self) {
        let Self::Nibble { slots, indices } = self else {
            return;
        };
        let mut wide = Box::new([Slot::VACANT; 256]);
        wide[..16].copy_from_slice(slots);
        let mut bytes = Box::new([0; Chunk::VOLUME]);
        for (pair, &byte) in
            bytes.as_chunks_mut::<2>().0.iter_mut().zip(indices.iter())
        {
            *pair = [byte & 15, byte >> 4];
        }
        *self = Self::Byte {
            slots: wide,
            indices: bytes,
        };
    }

    /// Stores the slots of the eight cells of `group`, in storage order.
    fn write_group(&mut self, group: usize, slots: [u8; 8]) {
        match self {
            Self::Nibble { indices, .. } => {
                for (byte, &[lo, hi]) in indices[group * 4..group * 4 + 4]
                    .iter_mut()
                    .zip(slots.as_chunks::<2>().0)
                {
                    *byte = lo | (hi << 4);
                }
            },
            Self::Byte { indices, .. } => {
                indices[group * 8..group * 8 + 8].copy_from_slice(&slots);
            },
        }
    }
}

/// Up to sixteen states take four bits per cell and up to 256 take a byte.
#[derive(Clone, Debug)]
pub struct ChunkPalette {
    live: usize,
    table: Table,
}

#[expect(
    clippy::indexing_slicing,
    reason = "cell ranges are bounded by LocalPos, and each stored index identifies an allocated slot"
)]
impl ChunkPalette {
    /// Creates a four-bit palette with every cell referencing the first state.
    pub(super) fn filled(id: BlockId) -> Self {
        let mut slots = [Slot::VACANT; 16];
        slots[0] = Slot {
            id,
            count: Chunk::VOLUME as u16,
        };
        Self {
            live: 1,
            table: Table::Nibble {
                slots,
                indices: Box::new([0; Chunk::VOLUME / 2]),
            },
        }
    }

    /// Returns both the slot and state so edits can release the previous reference.
    #[inline]
    pub(super) fn cell(&self, index: usize) -> (usize, BlockId) {
        match &self.table {
            Table::Nibble { slots, indices } => {
                let slot =
                    usize::from((indices[index / 2] >> ((index % 2) * 4)) & 15);
                (slot, slots[slot].id)
            },
            Table::Byte { slots, indices } => {
                let slot = usize::from(indices[index]);
                (slot, slots[slot].id)
            },
        }
    }

    /// Reuses vacated slots before widening; false means the edit requires dense storage.
    pub(super) fn replace(
        &mut self,
        index: usize,
        old: usize,
        id: BlockId,
    ) -> bool {
        let released = &mut self.table.slots_mut()[old];
        released.count -= 1;
        let emptied = released.count == 0;
        self.live -= usize::from(emptied);
        // Existing live states take priority over reusable holes in the local table.
        let slot = match self.table.slot_for(self.live, id) {
            Some(slot) => slot,
            None if matches!(self.table, Table::Nibble { .. }) => {
                self.table.widen();
                16
            },
            None => {
                // Keep the source valid for the caller that decodes it into full-width cells.
                self.table.slots_mut()[old].count += 1;
                self.live += usize::from(emptied);
                return false;
            },
        };
        let entry = &mut self.table.slots_mut()[slot];
        self.live += usize::from(entry.count == 0);
        entry.id = id;
        entry.count += 1;
        match &mut self.table {
            Table::Nibble { indices, .. } => {
                let shift = (index % 2) * 4;
                let pair = &mut indices[index / 2];
                *pair = (*pair & !(15 << shift)) | ((slot as u8) << shift);
            },
            Table::Byte { indices, .. } => indices[index] = slot as u8,
        }
        true
    }

    /// A single live state can be represented directly regardless of slot assignment.
    pub(super) fn uniform(&self) -> bool {
        self.live == 1
    }

    /// The live count avoids queueing byte palettes that will not fit four-bit indices.
    pub(super) fn can_narrow(&self) -> bool {
        matches!(self.table, Table::Byte { .. }) && self.live <= 16
    }

    /// Compacts a byte palette directly to paired indices, remapping live entries once.
    pub(super) fn narrowed(&self) -> Option<Self> {
        let Table::Byte { slots, indices } = &self.table else {
            return None;
        };
        if self.live > 16 {
            return None;
        }
        let mut remap = [0u8; 256];
        let mut narrow = [Slot::VACANT; 16];
        let mut next = 0;
        for (old, &entry) in slots.iter().enumerate() {
            if entry.count != 0 {
                remap[old] = next as u8;
                narrow[next] = entry;
                next += 1;
            }
        }
        let mut packed = Box::new([0; Chunk::VOLUME / 2]);
        for (byte, &[lo, hi]) in
            packed.iter_mut().zip(indices.as_chunks::<2>().0)
        {
            *byte = remap[usize::from(lo)] | (remap[usize::from(hi)] << 4);
        }
        Some(Self {
            live: self.live,
            table: Table::Nibble {
                slots: narrow,
                indices: packed,
            },
        })
    }

    /// Encodes `cells` in one pass, starting with four-bit indices and widening what is
    /// already written once a seventeenth state appears; `None` past 256 states.
    /// Eight cells at a time, so common runs of air and rock need a single table lookup.
    pub(super) fn encode(cells: &[BlockId; Chunk::VOLUME]) -> Option<Self> {
        let mut states = Vec::with_capacity(16);
        states.push(Slot {
            id: cells[0],
            count: 0,
        });
        // Full ID verification keeps the low-byte cache valid for pack-defined u16 states.
        let mut cache = [0u8; 256];
        let mut slot_of = |id: BlockId, count: u16| {
            let entry = &mut cache[usize::from(id.0 as u8)];
            if states[usize::from(*entry)].id != id {
                if let Some(slot) = states.iter().position(|s| s.id == id) {
                    *entry = slot as u8;
                } else {
                    if states.len() == 256 {
                        return None;
                    }
                    *entry = states.len() as u8;
                    states.push(Slot { id, count: 0 });
                }
            }
            states[usize::from(*entry)].count += count;
            Some(*entry)
        };
        let mut table = Table::Nibble {
            slots: [Slot::VACANT; 16],
            indices: Box::new([0; Chunk::VOLUME / 2]),
        };
        for (index, group) in cells.as_chunks::<8>().0.iter().enumerate() {
            let [first, ..] = *group;
            let slots = if group == &[first; 8] {
                [slot_of(first, 8)?; 8]
            } else {
                let mut slots = [0; 8];
                for (slot, &state) in slots.iter_mut().zip(group) {
                    *slot = slot_of(state, 1)?;
                }
                slots
            };
            if matches!(table, Table::Nibble { .. })
                && slots.iter().any(|&slot| slot >= 16)
            {
                table.widen();
            }
            table.write_group(index, slots);
        }
        let live = states.len();
        table.slots_mut()[..live].copy_from_slice(&states);
        Some(Self { live, table })
    }

    /// Decodes an even-aligned range directly into a mesher row or a dense block buffer.
    #[inline]
    pub(super) fn decode<const N: usize>(
        &self,
        start: usize,
        out: &mut [BlockId; N],
    ) {
        match &self.table {
            Table::Nibble { slots, indices } => {
                for (&byte, pair) in indices[start / 2..start / 2 + N / 2]
                    .iter()
                    .zip(out.as_chunks_mut::<2>().0)
                {
                    *pair = [
                        slots[usize::from(byte & 15)].id,
                        slots[usize::from(byte >> 4)].id,
                    ];
                }
            },
            Table::Byte { slots, indices } => {
                for (&slot, cell) in indices[start..start + N].iter().zip(out) {
                    *cell = slots[usize::from(slot)].id;
                }
            },
        }
    }

    /// Tests only states with a live palette slot.
    pub(super) fn any_matching(
        &self,
        mut matches: impl FnMut(BlockId) -> bool,
    ) -> bool {
        self.table
            .slots()
            .iter()
            .any(|s| s.count != 0 && matches(s.id))
    }

    /// Classifies each live state once, skipping the index buffer when none are requested.
    pub(super) fn for_each_matching(
        &self,
        mut matches: impl FnMut(BlockId) -> bool,
        mut visit: impl FnMut(usize, BlockId),
    ) {
        let slots = self.table.slots();
        let mut accepted = [false; 256];
        for (keep, slot) in accepted.iter_mut().zip(slots) {
            *keep = slot.count != 0 && matches(slot.id);
        }
        if !accepted.contains(&true) {
            return;
        }
        let mut emit = |i, slot: u8| {
            if accepted[usize::from(slot)] {
                visit(i, slots[usize::from(slot)].id);
            }
        };
        match &self.table {
            Table::Nibble { indices, .. } => {
                for (i, &pair) in indices.iter().enumerate() {
                    emit(2 * i, pair & 15);
                    emit(2 * i + 1, pair >> 4);
                }
            },
            Table::Byte { indices, .. } => {
                for (i, &slot) in indices.iter().enumerate() {
                    emit(i, slot);
                }
            },
        }
    }
}
