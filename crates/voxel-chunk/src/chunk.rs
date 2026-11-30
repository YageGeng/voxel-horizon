//! Block storage of one chunk.

use std::sync::{Arc, OnceLock};

use voxel_block::{BlockId, EmissionTable};

use crate::{LightSources, LocalPos, light::SourceIndex};

/// Mixed block storage and the lazily built source index shared by all readers of this snapshot.
#[derive(Clone, Debug)]
pub struct IndexedStorage<T> {
    data: T,
    lights: OnceLock<SourceIndex>,
}

impl<T> From<T> for IndexedStorage<T> {
    /// A newly built mixed chunk is indexed on its first lighting query.
    fn from(data: T) -> Self {
        Self {
            data,
            lights: OnceLock::new(),
        }
    }
}

/// Dense cells keep their original allocation when a palette cannot represent them.
type DenseCells = Box<[BlockId; Chunk::VOLUME]>;

/// Blocks of a 32³ chunk, with constant-time random reads in every representation.
#[derive(Clone, Debug)]
pub enum Chunk {
    /// Every cell holds the same state.
    Uniform(BlockId),
    /// Two four-bit palette indices per byte for up to sixteen live states.
    Paletted(Box<IndexedStorage<ChunkPalette>>),
    /// One full-width state per cell for chunks with more than sixteen states.
    Dense(Box<IndexedStorage<DenseCells>>),
}

impl Chunk {
    /// Edge length of a cubic chunk in blocks.
    pub const SIZE: i32 = 32;
    /// Number of cells in a chunk.
    pub const VOLUME: usize = 32 * 32 * 32;

    /// State at `p`.
    #[must_use]
    pub fn get(&self, p: LocalPos) -> BlockId {
        self.at_index(p.index())
    }

    /// Reads a cell whose index was obtained from a local position or a bounded row.
    #[inline]
    #[expect(
        clippy::indexing_slicing,
        reason = "the caller supplies an in-chunk index"
    )]
    pub(crate) fn at_index(&self, index: usize) -> BlockId {
        match self {
            Self::Uniform(id) => *id,
            Self::Paletted(storage) => {
                storage.data.states[storage.data.slot(index)]
            }
            Self::Dense(storage) => storage.data[index],
        }
    }

    /// Writes `id` at `p` and returns the previous state.
    #[expect(
        clippy::indexing_slicing,
        reason = "local positions and four-bit slots are bounded"
    )]
    pub fn set(&mut self, p: LocalPos, id: BlockId) -> BlockId {
        let index = p.index();
        if let Self::Uniform(current) = *self {
            if id == current {
                return current;
            }
            *self = Self::Paletted(ChunkPalette::filled(current));
        }
        match self {
            Self::Paletted(storage) => {
                let palette = &mut storage.data;
                let old_slot = palette.slot(index);
                let old = palette.states[old_slot];
                if old == id {
                    return old;
                }
                if let Some(lights) = storage.lights.get_mut() {
                    lights.replace(p, old, id);
                }
                // Release first: replacing the only cell of a state can reuse its slot
                // even when all sixteen slots were occupied before this edit.
                palette.counts[old_slot] -= 1;
                if let Some(slot) = palette.slot_for_write(id) {
                    palette.states[slot] = id;
                    palette.counts[slot] += 1;
                    if usize::from(palette.counts[slot]) == Self::VOLUME {
                        *self = Self::Uniform(id);
                    } else {
                        let byte = &mut palette.pairs[index / 2];
                        let shift = (index % 2) * 4;
                        *byte =
                            (*byte & !(15 << shift)) | ((slot as u8) << shift);
                    }
                } else {
                    // High-diversity edits pay a single expansion; subsequent reads and
                    // writes use the full-width array directly.
                    let mut cells = Box::new([BlockId::AIR; Self::VOLUME]);
                    palette.decode(&palette.pairs, cells.as_mut_slice());
                    cells[index] = id;
                    *self = Self::Dense(Box::new(IndexedStorage {
                        data: cells,
                        lights: std::mem::take(&mut storage.lights),
                    }));
                }
                old
            }
            Self::Dense(storage) => {
                let old = std::mem::replace(&mut storage.data[index], id);
                if let Some(lights) = storage.lights.get_mut() {
                    lights.replace(p, old, id);
                }
                old
            }
            Self::Uniform(current) => *current,
        }
    }

    /// The single state of a uniform chunk.
    #[must_use]
    pub fn uniform(&self) -> Option<BlockId> {
        match self {
            Self::Uniform(id) => Some(*id),
            _ => None,
        }
    }

    /// Builds cells in storage order and selects the smallest supported representation.
    pub fn from_fn(mut f: impl FnMut(LocalPos) -> BlockId) -> Self {
        let cells = Box::new(std::array::from_fn(|index| {
            f(LocalPos::from_index(index).unwrap_or_default())
        }));
        cells.into()
    }

    /// Reuses emitter positions across workers and block edits without rescanning dense neighbors.
    pub fn light_sources(&self, table: &EmissionTable) -> LightSources<'_> {
        let cache = match self {
            Self::Uniform(id) => {
                return LightSources::Uniform(table.level(*id));
            }
            Self::Paletted(storage) => &storage.lights,
            Self::Dense(storage) => &storage.lights,
        };
        let collect = || {
            let mut cells = Vec::new();
            self.for_each_matching(
                |id| table.level(id) > 0,
                |pos, id| {
                    cells.push((pos.index() as u16, table.level(id)));
                },
            );
            cells
        };
        cache
            .get_or_init(|| SourceIndex::new(table, collect()))
            .sources(table, collect)
    }

    /// Returns a compact cache entry while any in-flight readers retain their original snapshot.
    pub fn compact_for_cache(self: &Arc<Self>) -> Arc<Self> {
        if let Self::Dense(storage) = self.as_ref()
            && let Some(compact) = Self::compact_cells(&storage.data)
        {
            return Arc::new(compact);
        }
        Arc::clone(self)
    }

    /// Selects uniform or palette storage when the dense cells fit either representation.
    fn compact_cells(cells: &[BlockId; Self::VOLUME]) -> Option<Self> {
        let [first, ..] = *cells;
        if cells.iter().all(|id| *id == first) {
            return Some(Self::Uniform(first));
        }
        ChunkPalette::encode(cells).map(Self::Paletted)
    }

    /// Returns whether a resident state satisfies `matches`, probing only live palette entries.
    pub fn any_matching(
        &self,
        mut matches: impl FnMut(BlockId) -> bool,
    ) -> bool {
        match self {
            Self::Uniform(id) => matches(*id),
            Self::Paletted(storage) => storage
                .data
                .states
                .iter()
                .zip(storage.data.counts.iter())
                .any(|(&id, &count)| count != 0 && matches(id)),
            Self::Dense(storage) => storage.data.iter().copied().any(matches),
        }
    }

    /// Visits matching cells in storage order, classifying paletted states once per call.
    #[expect(
        clippy::indexing_slicing,
        reason = "four-bit indices address sixteen aligned slots"
    )]
    pub fn for_each_matching(
        &self,
        mut matches: impl FnMut(BlockId) -> bool,
        mut visit: impl FnMut(LocalPos, BlockId),
    ) {
        let mut emit = |i, id| {
            if let Some(p) = LocalPos::from_index(i) {
                visit(p, id);
            }
        };
        match self {
            Self::Uniform(id) => {
                if matches(*id) {
                    for i in 0..Self::VOLUME {
                        emit(i, *id);
                    }
                }
            }
            Self::Paletted(storage) => {
                let palette = &storage.data;
                // A chunk without a matching palette entry skips its entire index buffer.
                let mut accepted = [false; 16];
                for ((&id, &count), keep) in palette
                    .states
                    .iter()
                    .zip(&palette.counts)
                    .zip(&mut accepted)
                {
                    *keep = count != 0 && matches(id);
                }
                if accepted.contains(&true) {
                    for (i, byte) in palette.pairs.iter().copied().enumerate() {
                        for (offset, slot) in
                            [byte & 15, byte >> 4].into_iter().enumerate()
                        {
                            let slot = usize::from(slot);
                            if accepted[slot] {
                                emit(i * 2 + offset, palette.states[slot]);
                            }
                        }
                    }
                }
            }
            Self::Dense(storage) => {
                for (i, &id) in storage.data.iter().enumerate() {
                    if matches(id) {
                        emit(i, id);
                    }
                }
            }
        }
    }

    /// Copies one aligned 32-cell x row into the mesher's scratch buffer.
    pub(crate) fn copy_row(&self, start: usize, out: &mut [BlockId; 32]) {
        match self {
            Self::Uniform(id) => out.fill(*id),
            Self::Paletted(storage) => {
                let palette = &storage.data;
                if let Some(row) = palette.pairs.get(start / 2..start / 2 + 16)
                {
                    palette.decode(row, out);
                }
            }
            Self::Dense(storage) => {
                if let Some(row) = storage.data.get(start..start + 32) {
                    out.copy_from_slice(row);
                }
            }
        }
    }
}

impl From<Box<[BlockId; Chunk::VOLUME]>> for Chunk {
    /// Keeps an already-filled dense allocation if it cannot fit a four-bit local palette.
    fn from(cells: Box<[BlockId; Chunk::VOLUME]>) -> Self {
        Self::compact_cells(&cells).unwrap_or_else(|| {
            Self::Dense(Box::new(IndexedStorage::from(cells)))
        })
    }
}

impl PartialEq for Chunk {
    /// Compares logical cells even when edit history assigned different slots or representations.
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Uniform(a), Self::Uniform(b)) => a == b,
            (Self::Dense(a), Self::Dense(b)) => a.data == b.data,
            _ => {
                (0..Self::VOLUME).all(|i| self.at_index(i) == other.at_index(i))
            }
        }
    }
}

impl Eq for Chunk {}

/// A chunk-local state table, its live reference counts and paired four-bit indices.
#[derive(Clone, Debug)]
pub struct ChunkPalette {
    states: [BlockId; 16],
    counts: [u16; 16],
    pairs: [u8; Chunk::VOLUME / 2],
}

impl ChunkPalette {
    /// Creates a first palette with every cell referencing slot zero.
    fn filled(id: BlockId) -> Box<IndexedStorage<Self>> {
        let mut counts = [0; 16];
        counts[0] = Chunk::VOLUME as u16;
        Box::new(IndexedStorage::from(Self {
            states: [id; 16],
            counts,
            pairs: [0; Chunk::VOLUME / 2],
        }))
    }

    /// Extracts the low or high nibble of the byte that owns this cell.
    #[inline]
    #[expect(
        clippy::indexing_slicing,
        reason = "the caller supplies an in-chunk index"
    )]
    fn slot(&self, index: usize) -> usize {
        usize::from((self.pairs[index / 2] >> ((index % 2) * 4)) & 15)
    }

    /// Finds an existing live state first so that a free slot never duplicates it.
    fn slot_for_write(&self, id: BlockId) -> Option<usize> {
        self.states
            .iter()
            .zip(&self.counts)
            .position(|(&state, &count)| count != 0 && state == id)
            .or_else(|| self.counts.iter().position(|count| *count == 0))
    }

    /// Encodes consecutive pairs, abandoning the palette when the seventeenth state appears.
    #[expect(
        clippy::indexing_slicing,
        reason = "cached slots are allocated below sixteen"
    )]
    fn encode(
        cells: &[BlockId; Chunk::VOLUME],
    ) -> Option<Box<IndexedStorage<Self>>> {
        let mut storage = Self::filled(cells[0]);
        let palette = &mut storage.data;
        palette.counts[0] = 0;
        let mut used = 1;
        // Cache by the low byte, verifying the full ID on every hit. This handles
        // arbitrary u16 states while keeping common terrain palettes on the fast path.
        let mut cache = [0_u8; 256];
        let ChunkPalette {
            states,
            counts,
            pairs,
        } = palette;
        let mut encode = |id: BlockId, count| {
            let entry = &mut cache[usize::from(id.0 as u8)];
            if states[usize::from(*entry)] != id {
                let slot = states[..used]
                    .iter()
                    .position(|&state| state == id)
                    .unwrap_or(used);
                if slot == 16 {
                    return None;
                }
                states[slot] = id;
                used = used.max(slot + 1);
                *entry = slot as u8;
            }
            counts[usize::from(*entry)] += count;
            Some(*entry)
        };
        // Eight-cell runs are common in rock, open air and sea. Classify and
        // count the whole run once, using the paired path near a material boundary.
        for (bytes, group) in pairs
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(cells.as_chunks::<8>().0)
        {
            let [first, ..] = *group;
            if group == &[first; 8] {
                bytes.fill(0x11 * encode(first, 8)?);
            } else {
                for (byte, &[lo, hi]) in
                    bytes.iter_mut().zip(group.as_chunks::<2>().0)
                {
                    *byte = encode(lo, 1)? | (encode(hi, 1)? << 4);
                }
            }
        }
        Some(storage)
    }

    /// Expands consecutive packed indices into full-width pairs for row copying or promotion.
    #[inline]
    #[expect(
        clippy::indexing_slicing,
        reason = "both nibbles address the sixteen-state palette"
    )]
    fn decode(&self, packed: &[u8], out: &mut [BlockId]) {
        for (&byte, pair) in packed.iter().zip(out.as_chunks_mut::<2>().0) {
            *pair = [
                self.states[usize::from(byte & 15)],
                self.states[usize::from(byte >> 4)],
            ];
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::LocalPos;
    use voxel_block::BlockId;

    /// Editing a uniform chunk allocates compact mixed storage.
    #[test]
    fn uniform_expands_on_first_different_write() {
        let mut c = Chunk::Uniform(BlockId::AIR);
        let p = LocalPos::new(1, 2, 3).unwrap();
        assert_eq!(c.set(p, BlockId(5)), BlockId::AIR);
        assert!(!matches!(c, Chunk::Dense(_)));
        assert_eq!(c.get(p), BlockId(5));
        assert_eq!(c.get(LocalPos::new(0, 0, 0).unwrap()), BlockId::AIR);
    }

    #[test]
    fn writing_same_value_keeps_uniform() {
        let mut c = Chunk::Uniform(BlockId(3));
        assert_eq!(
            c.set(LocalPos::new(4, 4, 4).unwrap(), BlockId(3)),
            BlockId(3)
        );
        assert_eq!(c.uniform(), Some(BlockId(3)));
    }

    #[test]
    fn make_mut_does_not_affect_snapshot() {
        let origin = LocalPos::new(0, 0, 0).unwrap();
        let mut a = Arc::new(Chunk::Uniform(BlockId(1)));
        let snap = Arc::clone(&a);
        Arc::make_mut(&mut a).set(origin, BlockId(2));
        assert_eq!(snap.get(origin), BlockId(1));
        assert_eq!(a.get(origin), BlockId(2));
    }

    #[test]
    fn from_fn_collapses_to_uniform() {
        assert_eq!(Chunk::from_fn(|_| BlockId(9)), Chunk::Uniform(BlockId(9)));
        let c = Chunk::from_fn(|p| {
            if p.as_ivec3().y < 16 {
                BlockId(1)
            } else {
                BlockId::AIR
            }
        });
        assert_eq!(c.get(LocalPos::new(3, 15, 7).unwrap()), BlockId(1));
        assert_eq!(c.get(LocalPos::new(3, 16, 7).unwrap()), BlockId::AIR);
    }

    /// Repeated edits recycle unused palette slots and release storage when the last edit is undone.
    #[test]
    fn replacing_palette_states_reuses_slots_and_returns_to_uniform() {
        let mut chunk = Chunk::Uniform(BlockId(u16::MAX));
        let first = LocalPos::new(0, 0, 0).unwrap();
        let next = LocalPos::new(1, 0, 0).unwrap();
        chunk.set(next, BlockId(60000));
        for id in 0..80 {
            chunk.set(first, BlockId(id));
            assert_eq!(chunk.get(next), BlockId(60000));
            assert!(!matches!(chunk, Chunk::Dense(_)));
        }
        assert_eq!(chunk.set(first, BlockId(u16::MAX)), BlockId(79));
        assert_eq!(chunk.set(next, BlockId(u16::MAX)), BlockId(60000));
        assert_eq!(chunk.uniform(), Some(BlockId(u16::MAX)));
    }

    /// Overflowing the compact palette preserves every cell, including odd and even nibbles.
    #[test]
    fn many_live_states_promote_without_changing_snapshot_or_other_cells() {
        let mut chunk = Arc::new(Chunk::from_fn(|p| {
            BlockId(50000 + (p.index() % 16) as u16)
        }));
        let snapshot = Arc::clone(&chunk);
        assert!(!matches!(snapshot.as_ref(), Chunk::Dense(_)));
        let last = LocalPos::new(31, 31, 31).unwrap();
        assert_eq!(
            Arc::make_mut(&mut chunk).set(last, BlockId(u16::MAX)),
            BlockId(50015)
        );
        assert!(matches!(chunk.as_ref(), Chunk::Dense(_)));
        for i in 0..Chunk::VOLUME {
            let p = LocalPos::from_index(i).unwrap();
            assert_eq!(snapshot.get(p), BlockId(50000 + (i % 16) as u16));
            assert_eq!(
                chunk.get(p),
                if p == last {
                    BlockId(u16::MAX)
                } else {
                    snapshot.get(p)
                }
            );
        }
    }

    /// Indexes survive COW, promotion and changes in emission, including alternate registry lookups.
    #[test]
    fn source_index_tracks_snapshot_edits_and_registry_levels() {
        use glam::IVec3;
        use std::borrow::Cow;
        let table: EmissionTable =
            (0..=16).map(|n| if n == 15 { 9 } else { 0 }).collect();
        let alternate: EmissionTable =
            (0..=16).map(|n| if n == 16 { 3 } else { 0 }).collect();
        let mut chunk = Arc::new(Chunk::Uniform(BlockId::AIR));
        let at = |n| LocalPos::from_index(n).unwrap();
        for n in 1..=15 {
            Arc::make_mut(&mut chunk).set(at(n), BlockId(n as u16));
        }
        let snapshot = Arc::clone(&chunk);
        let LightSources::Sparse(Cow::Borrowed(original)) =
            snapshot.light_sources(&table)
        else {
            panic!("cached palette")
        };
        assert_eq!(original, [(15, 9)]);
        // Keep the snapshot alive while inserting the seventeenth state and moving the lamp.
        Arc::make_mut(&mut chunk).set(at(16), BlockId(16));
        Arc::make_mut(&mut chunk).set(at(17), BlockId(15));
        Arc::make_mut(&mut chunk).set(at(15), BlockId::AIR);
        let LightSources::Sparse(Cow::Borrowed(sources)) =
            chunk.light_sources(&table)
        else {
            panic!("cached dense chunk")
        };
        assert_eq!(sources, [(17, 9)]);
        let LightSources::Sparse(again) = chunk.light_sources(&table) else {
            panic!("same cache")
        };
        assert!(std::ptr::eq(again.as_ref(), sources));
        assert_eq!(original, [(15, 9)]);
        assert_eq!(chunk.light_sources(&alternate).level_at(IVec3::X * 16), 3);
        assert_eq!(chunk.light_sources(&table).level_at(IVec3::X * 16), 8);
        Arc::make_mut(&mut chunk).set(at(17), BlockId::AIR);
        assert_eq!(chunk.light_sources(&table).level_at(IVec3::X * 17), 0);
        assert_eq!(
            Chunk::Uniform(BlockId(15))
                .light_sources(&table)
                .level_at(IVec3::X * 33),
            7
        );
    }

    /// Concurrently held queries for another content pack must share their index across reads.
    #[test]
    fn alternate_light_tables_reuse_sources_until_the_chunk_changes() {
        let mut chunk = Chunk::from_fn(|p| BlockId((p.index() % 17) as u16));
        let table = |lamp| {
            (0..17)
                .map(|i| if i == lamp { 15 } else { 0 })
                .collect::<EmissionTable>()
        };
        let primary = table(16);
        let alternate = table(1);
        let third = table(2);
        let pos = LocalPos::new(1, 0, 0).unwrap();
        let _ = chunk.light_sources(&primary);
        let first = chunk.light_sources(&alternate);
        let _ = chunk.light_sources(&third);
        let second = chunk.light_sources(&alternate);
        let entries = |view: &LightSources<'_>| match view {
            LightSources::Sparse(cells) => cells.as_ptr(),
            LightSources::Shared(cells) => cells.as_ptr(),
            LightSources::Uniform(_) => panic!("expected mixed storage"),
        };
        assert_eq!(entries(&first), entries(&second));
        drop((first, second));
        chunk.set(pos, BlockId::AIR);
        assert!(chunk.light_sources(&alternate).level_at(pos.as_ivec3()) < 15);
    }

    /// Cache compaction preserves dense snapshots and only replaces representations that shrink.
    #[test]
    fn cache_compaction_preserves_live_states_and_shares_unchanged_storage() {
        let mut chunk =
            Arc::new(Chunk::from_fn(|p| BlockId((p.index() % 17) as u16)));
        assert!(matches!(chunk.as_ref(), Chunk::Dense(_)));
        assert!(Arc::ptr_eq(&chunk.compact_for_cache(), &chunk));
        let snapshot = Arc::clone(&chunk);
        for i in (16..Chunk::VOLUME).step_by(17) {
            Arc::make_mut(&mut chunk)
                .set(LocalPos::from_index(i).unwrap(), BlockId::AIR);
        }
        let cached = chunk.compact_for_cache();
        assert!(matches!(cached.as_ref(), Chunk::Paletted(_)));
        assert_eq!(cached, chunk);
        assert!(Arc::ptr_eq(&cached.compact_for_cache(), &cached));
        assert_eq!(
            snapshot.get(LocalPos::from_index(16).unwrap()),
            BlockId(16)
        );
    }

    /// Palette predicates see only live IDs, and matching positions keep dense storage order.
    #[test]
    fn matching_cells_remain_ordered_and_removed_states_disappear() {
        let mut chunk = Chunk::Uniform(BlockId(1));
        let a = LocalPos::new(0, 1, 0).unwrap();
        let b = LocalPos::new(1, 1, 0).unwrap();
        let c = LocalPos::new(31, 31, 31).unwrap();
        chunk.set(c, BlockId(1025));
        chunk.set(a, BlockId(257));
        chunk.set(b, BlockId(u16::MAX));
        chunk.set(c, BlockId(257));
        assert!(!chunk.any_matching(|id| id == BlockId(1025)));
        assert!(chunk.any_matching(|id| id == BlockId(u16::MAX)));
        let mut cells = Vec::new();
        let mut classified = Vec::new();
        chunk.for_each_matching(
            |id| {
                classified.push(id);
                id != BlockId(1)
            },
            |p, id| cells.push((p, id)),
        );
        classified.sort_unstable();
        assert_eq!(classified, [BlockId(1), BlockId(257), BlockId(u16::MAX)]);
        assert_eq!(
            cells,
            [(a, BlockId(257)), (b, BlockId(u16::MAX)), (c, BlockId(257))]
        );
    }
}
