//! Chunk-local block states and their packed cell indices.

use voxel_block::{BlockId, Face};

use super::Chunk;
use crate::LocalPos;

/// A first-occurrence palette and a compact mapping back to a borrowed chunk.
/// The disk and wire encoders append cells directly after their distinct headers.
pub struct PaletteSnapshot<'a> {
    chunk: &'a Chunk,
    states: Vec<BlockId>,
    remap: Vec<u16>,
}

impl<'a> From<&'a Chunk> for PaletteSnapshot<'a> {
    /// Recycled slots are not stable snapshot IDs. Discover their order once,
    /// stopping early when every live slot in a packed table has been seen.
    #[expect(
        clippy::indexing_slicing,
        reason = "slot indices fit the table or the maximum observed state ID"
    )]
    fn from(chunk: &'a Chunk) -> Self {
        let (states, remap) = match chunk {
            Chunk::Uniform(id) => (vec![*id], Vec::new()),
            Chunk::Paletted(storage) => {
                let palette = &storage.data;
                let mut states = Vec::with_capacity(palette.live);
                let mut remap = vec![u16::MAX; palette.table.slots().len()];
                for i in 0..Chunk::VOLUME {
                    let (index, id) = palette.cell(i);
                    if remap[index] == u16::MAX {
                        remap[index] = states.len() as u16;
                        states.push(id);
                        if states.len() == palette.live {
                            break;
                        }
                    }
                }
                (states, remap)
            },
            Chunk::Dense(storage) => {
                // Edited dense chunks can fall back below either width boundary.
                let cells = &storage.data;
                let max = cells.iter().map(|id| id.0).max().unwrap_or(0);
                let mut remap = vec![u16::MAX; usize::from(max) + 1];
                let mut states = Vec::with_capacity(remap.len().min(512));
                for &id in cells.iter() {
                    let slot = &mut remap[usize::from(id.0)];
                    if *slot == u16::MAX {
                        *slot = states.len() as u16;
                        states.push(id);
                    }
                }
                (states, remap)
            },
        };
        Self {
            chunk,
            states,
            remap,
        }
    }
}

impl PaletteSnapshot<'_> {
    /// State IDs in the order required by the encoded cells.
    pub fn states(&self) -> &[BlockId] {
        &self.states
    }

    /// Number of bytes following the header, including the zero-width uniform case.
    pub fn cell_bytes(&self) -> usize {
        match self.states.len() {
            1 => 0,
            2..=256 => Chunk::VOLUME,
            _ => 2 * Chunk::VOLUME,
        }
    }

    /// Expand packed indices into their final byte width without a cell-sized scratch vector.
    #[expect(
        clippy::indexing_slicing,
        reason = "the immutable chunk supplied every key in this snapshot"
    )]
    pub fn write_cells(&self, output: &mut Vec<u8>) {
        if self.states.len() == 1 {
            return;
        }
        // Each packed pair and each wide index writes exactly two bytes.
        // Size the tail once to keep the inner loops free of capacity checks.
        let start = output.len();
        output.resize(start + self.cell_bytes(), 0);
        let cells = output.split_at_mut(start).1;
        let narrow = |slot: u8| self.remap[usize::from(slot)] as u8;
        match self.chunk {
            Chunk::Uniform(_) => {},
            Chunk::Paletted(storage) => match &storage.data.table {
                Table::Nibble { indices, .. } => {
                    for (target, &pair) in cells
                        .as_chunks_mut::<2>()
                        .0
                        .iter_mut()
                        .zip(indices.iter())
                    {
                        *target = [narrow(pair & 15), narrow(pair >> 4)];
                    }
                },
                Table::Byte { indices, .. } => {
                    for (target, &slot) in cells.iter_mut().zip(indices.iter())
                    {
                        *target = narrow(slot);
                    }
                },
            },
            Chunk::Dense(storage) => {
                let slots =
                    storage.data.iter().map(|id| self.remap[usize::from(id.0)]);
                if self.states.len() <= 256 {
                    for (target, slot) in cells.iter_mut().zip(slots) {
                        *target = slot as u8;
                    }
                } else {
                    for (target, slot) in
                        cells.as_chunks_mut::<2>().0.iter_mut().zip(slots)
                    {
                        *target = slot.to_le_bytes();
                    }
                }
            },
        }
    }
}

impl Chunk {
    /// Return standalone first-seen states and little-endian cell indices.
    #[must_use]
    pub fn encode_palette(&self) -> (Vec<BlockId>, Vec<u8>) {
        let snapshot = PaletteSnapshot::from(self);
        let mut bytes = Vec::new();
        snapshot.write_cells(&mut bytes);
        (snapshot.states, bytes)
    }

    /// Validate the exact byte count and every index after the caller resolves the states.
    pub fn decode_palette(
        palette: &[BlockId],
        cells: &[u8],
    ) -> Result<Self, &'static str> {
        if let [only] = palette {
            return if cells.is_empty() {
                Ok(Self::Uniform(*only))
            } else {
                Err("uniform chunk contains cells")
            };
        }
        let width = match palette.len() {
            2..=256 => 1,
            257..=Self::VOLUME => 2,
            _ => return Err("invalid palette count"),
        };
        if cells.len() != Self::VOLUME * width {
            return Err("incorrect cell count");
        }
        let mut decoded = Box::new([BlockId::AIR; Self::VOLUME]);
        for (target, bytes) in decoded.iter_mut().zip(cells.chunks_exact(width))
        {
            let slot = match *bytes {
                [lo] => u16::from(lo),
                [lo, hi] => u16::from_le_bytes([lo, hi]),
                _ => return Err("invalid cell width"),
            };
            *target = *palette
                .get(usize::from(slot))
                .ok_or("invalid palette slot")?;
        }
        Ok(Self::from(decoded))
    }
}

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

    /// Share the live-slot classifier across full, early-exit and boundary scans.
    fn matching_slots(
        &self,
        mut matches: impl FnMut(BlockId) -> bool,
    ) -> Option<[bool; 256]> {
        let slots = self.table.slots();
        let mut accepted = [false; 256];
        for (keep, slot) in accepted.iter_mut().zip(slots) {
            *keep = slot.count != 0 && matches(slot.id);
        }
        accepted.contains(&true).then_some(accepted)
    }

    /// Stop at the first accepted slot, testing the low nibble before the high one.
    pub(super) fn first_matching(
        &self,
        matches: impl FnMut(BlockId) -> bool,
    ) -> Option<usize> {
        let accepted = self.matching_slots(matches)?;
        match &self.table {
            Table::Nibble { indices, .. } => {
                indices.iter().enumerate().find_map(|(i, &pair)| {
                    if accepted[usize::from(pair & 15)] {
                        Some(2 * i)
                    } else {
                        accepted[usize::from(pair >> 4)].then_some(2 * i + 1)
                    }
                })
            },
            Table::Byte { indices, .. } => {
                indices.iter().position(|&slot| accepted[usize::from(slot)])
            },
        }
    }

    /// Reject a sealed face by slot index, without decoding a state per boundary cell.
    pub(super) fn any_matching_on_face(
        &self,
        side: Face,
        matches: impl FnMut(BlockId) -> bool,
    ) -> bool {
        self.matching_slots(matches).is_some_and(|accepted| {
            LocalPos::face(side).any(|p| accepted[self.cell(p.index()).0])
        })
    }

    /// Visit all matching positions, reusing one classification per live state.
    pub(super) fn for_each_matching(
        &self,
        matches: impl FnMut(BlockId) -> bool,
        mut visit: impl FnMut(usize, BlockId),
    ) {
        let Some(accepted) = self.matching_slots(matches) else {
            return;
        };
        let slots = self.table.slots();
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::LocalPos;

    /// Recycled slots and holes must yield exactly the same snapshot as a dense scan.
    #[test]
    fn snapshots_keep_first_seen_order_after_slot_reuse() {
        for count in [8, 16, 90, 256] {
            let mut edited = Chunk::Uniform(BlockId(51_000));
            for i in 1..count {
                edited.set(LocalPos::from_index(i).unwrap(), BlockId(i as u16));
            }
            edited.set(LocalPos::from_index(1).unwrap(), BlockId(51_000));
            edited.set(LocalPos::from_index(2).unwrap(), BlockId(3));
            edited.set(LocalPos::from_index(0).unwrap(), BlockId(u16::MAX));
            let dense = Chunk::dense_from_fn(|p| edited.get(p));
            let (states, cells) = edited.encode_palette();
            assert_eq!(
                states[..3],
                [BlockId(u16::MAX), BlockId(51_000), BlockId(3)]
            );
            assert_eq!(states.len(), count - 1);
            assert_eq!(cells[..4], [0, 1, 2, 2]);
            assert_eq!(cells.len(), Chunk::VOLUME);
            let snapshot = PaletteSnapshot::from(&edited);
            let mut raw = Vec::with_capacity(2 + snapshot.cell_bytes());
            raw.extend_from_slice(b"VH");
            let initial = raw.as_ptr();
            snapshot.write_cells(&mut raw);
            assert_eq!(initial, raw.as_ptr());
            assert_eq!(&raw[2..], &cells);
            assert_eq!((states, cells), dense.encode_palette());
        }
    }
}
