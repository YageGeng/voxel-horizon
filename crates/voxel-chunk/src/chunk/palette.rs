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

/// The buffer holds two indices per byte up to sixteen states and one per byte up to 256.
#[derive(Clone, Debug)]
pub struct ChunkPalette {
    slots: Vec<Slot>,
    live: usize,
    indices: Box<[u8]>,
}

#[expect(
    clippy::indexing_slicing,
    reason = "cell ranges are bounded by LocalPos, and each stored index identifies an allocated slot"
)]
impl ChunkPalette {
    const PACKED_LEN: usize = Chunk::VOLUME / 2;

    /// Creates a four-bit palette with every cell referencing the first state.
    pub(super) fn filled(id: BlockId) -> Self {
        let mut slots = vec![Slot { id, count: 0 }; 16];
        slots[0].count = Chunk::VOLUME as u16;
        Self {
            slots,
            live: 1,
            indices: vec![0; Self::PACKED_LEN].into_boxed_slice(),
        }
    }

    /// Returns both the slot and state so edits can release the previous reference.
    #[inline]
    pub(super) fn cell(&self, index: usize) -> (usize, BlockId) {
        let slot = if self.indices.len() == Self::PACKED_LEN {
            (self.indices[index / 2] >> ((index % 2) * 4)) & 15
        } else {
            self.indices[index]
        };
        (usize::from(slot), self.slots[usize::from(slot)].id)
    }

    /// Reuses vacated slots before widening; false means the edit requires dense storage.
    pub(super) fn replace(
        &mut self,
        index: usize,
        old: usize,
        id: BlockId,
    ) -> bool {
        self.slots[old].count -= 1;
        self.live -= usize::from(self.slots[old].count == 0);
        // Existing live states take priority over reusable holes in the local table.
        let slot = if let Some(slot) =
            self.slots.iter().position(|s| s.id == id && s.count != 0)
        {
            slot
        } else if self.live < self.slots.len() {
            self.slots
                .iter()
                .position(|s| s.count == 0)
                .expect("a vacant palette slot")
        } else if self.slots.len() == 16 {
            self.slots.resize(256, Slot::VACANT);
            16
        } else {
            // Keep the source valid for the caller that decodes it into full-width cells.
            self.slots[old].count += 1;
            return false;
        };
        let entry = &mut self.slots[slot];
        self.live += usize::from(entry.count == 0);
        entry.id = id;
        entry.count += 1;

        if self.indices.len() == Self::PACKED_LEN {
            if slot < 16 {
                let shift = (index % 2) * 4;
                let pair = &mut self.indices[index / 2];
                *pair = (*pair & !(15 << shift)) | ((slot as u8) << shift);
                return true;
            }
            // Widen once while preserving existing slot numbers, including holes from past edits.
            self.indices = self
                .indices
                .iter()
                .flat_map(|&b| [b & 15, b >> 4])
                .collect();
        }
        self.indices[index] = slot as u8;
        true
    }

    /// A single live state can be represented directly regardless of slot assignment.
    pub(super) fn uniform(&self) -> bool {
        self.live == 1
    }

    /// The live count avoids queueing byte palettes that will not fit four-bit indices.
    pub(super) fn can_narrow(&self) -> bool {
        self.indices.len() == Chunk::VOLUME && self.live <= 16
    }

    /// Compacts a byte palette directly to paired indices, remapping live entries once.
    pub(super) fn narrowed(&self) -> Option<Self> {
        if !self.can_narrow() {
            return None;
        }
        let mut remap = [0u8; 256];
        let mut slots = Vec::with_capacity(16);
        for (old, &entry) in self.slots.iter().enumerate() {
            if entry.count != 0 {
                remap[old] = slots.len() as u8;
                slots.push(entry);
            }
        }
        slots.resize(16, Slot::VACANT);
        let indices = self
            .indices
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&[lo, hi]| {
                remap[usize::from(lo)] | (remap[usize::from(hi)] << 4)
            })
            .collect();
        Some(Self {
            slots,
            live: self.live,
            indices,
        })
    }

    /// Tries the small terrain representation first and retries at byte width on overflow.
    pub(super) fn encode(cells: &[BlockId; Chunk::VOLUME]) -> Option<Self> {
        Self::encode_width::<4>(cells)
            .or_else(|| Self::encode_width::<8>(cells))
    }

    /// Encodes eight cells per group so common runs of air and rock need a single table lookup.
    fn encode_width<const BITS: usize>(
        cells: &[BlockId; Chunk::VOLUME],
    ) -> Option<Self> {
        let mut indices = vec![0; Chunk::VOLUME * BITS / 8].into_boxed_slice();
        let mut slots = Vec::with_capacity(1 << BITS);
        slots.push(Slot {
            id: cells[0],
            count: 0,
        });
        // Full ID verification keeps the low-byte cache valid for pack-defined u16 states.
        let mut cache = [0u8; 256];
        let mut encode = |id: BlockId, count| {
            let entry = &mut cache[usize::from(id.0 as u8)];
            if slots[usize::from(*entry)].id != id {
                if let Some(slot) = slots.iter().position(|s| s.id == id) {
                    *entry = slot as u8;
                } else {
                    if slots.len() == 1 << BITS {
                        return None;
                    }
                    *entry = slots.len() as u8;
                    slots.push(Slot { id, count: 0 });
                }
            }
            slots[usize::from(*entry)].count += count;
            Some(*entry)
        };
        for (bytes, group) in indices
            .as_chunks_mut::<BITS>()
            .0
            .iter_mut()
            .zip(cells.as_chunks::<8>().0)
        {
            let [first, ..] = *group;
            if group == &[first; 8] {
                let slot = encode(first, 8)?;
                bytes.fill(if BITS == 4 { 0x11 * slot } else { slot });
            } else if BITS == 4 {
                for (byte, &[lo, hi]) in
                    bytes.iter_mut().zip(group.as_chunks::<2>().0)
                {
                    *byte = encode(lo, 1)? | (encode(hi, 1)? << 4);
                }
            } else {
                for (byte, &state) in bytes.iter_mut().zip(group) {
                    *byte = encode(state, 1)?;
                }
            }
        }
        let live = slots.len();
        slots.resize(1 << BITS, Slot::VACANT);
        Some(Self {
            live,
            slots,
            indices,
        })
    }

    /// Decodes an even-aligned range directly into a mesher row or a dense block buffer.
    #[inline]
    pub(super) fn decode<const N: usize>(
        &self,
        start: usize,
        out: &mut [BlockId; N],
    ) {
        if self.indices.len() == Self::PACKED_LEN {
            // Validate the table width once per row, outside the per-cell lookup loop.
            let slots = self
                .slots
                .first_chunk::<16>()
                .expect("four-bit state table");
            for (&byte, pair) in self.indices[start / 2..start / 2 + N / 2]
                .iter()
                .zip(out.as_chunks_mut::<2>().0)
            {
                *pair = [
                    slots[usize::from(byte & 15)].id,
                    slots[usize::from(byte >> 4)].id,
                ];
            }
        } else {
            let slots = self
                .slots
                .first_chunk::<256>()
                .expect("eight-bit state table");
            for (&slot, cell) in self.indices[start..start + N].iter().zip(out)
            {
                *cell = slots[usize::from(slot)].id;
            }
        }
    }

    /// Tests only states with a live palette slot.
    pub(super) fn any_matching(
        &self,
        mut matches: impl FnMut(BlockId) -> bool,
    ) -> bool {
        self.slots.iter().any(|s| s.count != 0 && matches(s.id))
    }

    /// Classifies each live state once, skipping the index buffer when none are requested.
    pub(super) fn for_each_matching(
        &self,
        mut matches: impl FnMut(BlockId) -> bool,
        mut visit: impl FnMut(usize, BlockId),
    ) {
        let mut accepted = [false; 256];
        for (keep, slot) in accepted.iter_mut().zip(&self.slots) {
            *keep = slot.count != 0 && matches(slot.id);
        }
        if !accepted[..self.slots.len()].contains(&true) {
            return;
        }
        let mut emit = |i, slot: u8| {
            if accepted[usize::from(slot)] {
                visit(i, self.slots[usize::from(slot)].id);
            }
        };
        if self.indices.len() == Self::PACKED_LEN {
            for (i, &pair) in self.indices.iter().enumerate() {
                emit(2 * i, pair & 15);
                emit(2 * i + 1, pair >> 4);
            }
        } else {
            for (i, &slot) in self.indices.iter().enumerate() {
                emit(i, slot);
            }
        }
    }
}
