//! Block storage of one chunk.

mod palette;
mod visual;
pub use palette::PaletteSnapshot;
pub use visual::VisualStorage;

use palette::ChunkPalette;
use std::sync::{Arc, OnceLock};

use voxel_block::{BlockId, EmissionTable, Face};

use crate::{LightSources, LocalPos, light::SourceIndex};

/// A committed edit is explicit even when the underlying fluid state does not change.
#[derive(
    Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize,
)]
pub enum CellEdit {
    Set(BlockId),
    RemoveOverlay,
    /// Installs an aquatic species without modifying the host water level.
    SetOverlay(BlockId),
}

/// Mixed block storage and the lazily built source index shared by all readers of this snapshot.
#[derive(Clone, Debug)]
pub struct IndexedStorage<T> {
    data: T,
    // Only decorated slices allocate a visual plane. Cloned snapshots share it until an edit.
    visuals: Option<Arc<VisualStorage>>,
    lights: OnceLock<SourceIndex>,
}

impl<T> From<T> for IndexedStorage<T> {
    /// A newly built mixed chunk is indexed on its first lighting query.
    fn from(data: T) -> Self {
        Self {
            data,
            visuals: None,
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
    /// Local indices use four bits for up to sixteen states or eight bits for up to 256.
    Paletted(Box<IndexedStorage<ChunkPalette>>),
    /// One full-width state per cell for chunks that exceed the local palette.
    Dense(Box<IndexedStorage<DenseCells>>),
}

impl Chunk {
    /// Edge length of a cubic chunk in blocks.
    pub const SIZE: i32 = 32;
    /// Number of cells in a chunk.
    pub const VOLUME: usize = 32 * 32 * 32;

    /// Attach sparse vegetation. Only occupied water needs a mixed snapshot.
    #[must_use]
    pub fn with_overlays(mut self, overlays: VisualStorage) -> Self {
        let occupied = overlays.entries().len() != 0;
        let values = occupied.then(|| Arc::new(overlays));
        if values.is_none() && self.visuals().is_none() {
            return self;
        }
        if let Self::Uniform(id) = self {
            self = Self::from(ChunkPalette::filled(id));
        }
        match &mut self {
            Self::Uniform(_) => {},
            Self::Dense(storage) => storage.visuals = values,
            Self::Paletted(storage) => storage.visuals = values,
        }
        self
    }

    /// Borrow the sparse overlays shared with mesh workers and serializers.
    pub fn visuals(&self) -> Option<&VisualStorage> {
        match self {
            Self::Uniform(_) => None,
            Self::Paletted(storage) => storage.visuals.as_deref(),
            Self::Dense(storage) => storage.visuals.as_deref(),
        }
    }

    /// Yield changed cells in storage order with their old and new primary states.
    /// Equal states indicate an overlay-only difference, which still affects meshing.
    pub fn changes_from(
        &self,
        baseline: &Self,
    ) -> impl Iterator<Item = (LocalPos, BlockId, BlockId)> {
        // A shared snapshot or an equal uniform layer has no cells to compare.
        let identical = std::ptr::eq(self, baseline)
            || matches!((self, baseline), (Self::Uniform(a), Self::Uniform(b)) if a == b);
        let len = if identical { 0 } else { Self::VOLUME };
        let (old, new) = (baseline.visuals(), self.visuals());
        let check_covers = !identical && old != new;
        let mut old =
            old.into_iter().flat_map(VisualStorage::entries).peekable();
        let mut new =
            new.into_iter().flat_map(VisualStorage::entries).peekable();
        (0..len).filter_map(move |index| {
            let before = baseline.at_index(index);
            let after = self.at_index(index);
            // Advance both sparse cursors even on a primary change, so a removed
            // cover cannot hide a later difference. No per-cell binary search.
            let here = |&(i, _): &(u16, BlockId)| usize::from(i) == index;
            let cover = check_covers && old.next_if(here) != new.next_if(here);
            (before != after || cover).then(|| {
                (
                    LocalPos::from_index(index).expect("in-chunk cell"),
                    before,
                    after,
                )
            })
        })
    }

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
            Self::Paletted(storage) => storage.data.cell(index).1,
            Self::Dense(storage) => storage.data[index],
        }
    }

    /// Apply a committed edit. Ordinary state writes stay idempotent, including water.
    pub fn apply_edit(&mut self, p: LocalPos, edit: CellEdit) -> BlockId {
        match edit {
            CellEdit::Set(id) => self.set(p, id),
            CellEdit::SetOverlay(id) => {
                // A uniform volume can acquire its first sparse cover without
                // changing the palette entry or any light source.
                let host = self.get(p);
                if id == BlockId::AIR {
                    return host;
                }
                if let Self::Uniform(_) = self {
                    *self = Self::from(ChunkPalette::filled(host));
                }
                match self {
                    Self::Uniform(_) => {},
                    Self::Paletted(storage) => {
                        VisualStorage::insert(&mut storage.visuals, p, id)
                    },
                    Self::Dense(storage) => {
                        VisualStorage::insert(&mut storage.visuals, p, id)
                    },
                }
                host
            },
            CellEdit::RemoveOverlay => {
                match self {
                    Self::Uniform(_) => {},
                    Self::Paletted(storage) => {
                        VisualStorage::clear(&mut storage.visuals, p.index())
                    },
                    Self::Dense(storage) => {
                        VisualStorage::clear(&mut storage.visuals, p.index())
                    },
                }
                self.get(p)
            },
        }
    }

    /// Writes `id` at `p` and returns the previous state.
    #[expect(
        clippy::indexing_slicing,
        reason = "local positions and palette slots are bounded"
    )]
    pub fn set(&mut self, p: LocalPos, id: BlockId) -> BlockId {
        let index = p.index();
        if let Self::Uniform(current) = *self {
            if id == current {
                return current;
            }
            *self = Self::from(ChunkPalette::filled(current));
        }
        match self {
            Self::Paletted(storage) => {
                let palette = &mut storage.data;
                let (old_slot, old) = palette.cell(index);
                if old == id {
                    return old;
                }
                // Changing a cell removes its attached aquatic plant.
                VisualStorage::clear(&mut storage.visuals, index);
                if let Some(lights) = storage.lights.get_mut() {
                    lights.replace(p, old, id);
                }
                if !palette.replace(index, old_slot, id) {
                    // The 257th live state needs a full-width cell array.
                    let mut cells = Box::new([BlockId::AIR; Self::VOLUME]);
                    palette.decode(0, cells.as_mut());
                    cells[index] = id;
                    *self = Self::Dense(Box::new(IndexedStorage {
                        data: cells,
                        visuals: storage.visuals.take(),
                        lights: std::mem::take(&mut storage.lights),
                    }));
                } else if storage.visuals.is_none() && palette.uniform() {
                    *self = Self::Uniform(id);
                }
                old
            },
            Self::Dense(storage) => {
                let old = std::mem::replace(&mut storage.data[index], id);
                if old != id {
                    VisualStorage::clear(&mut storage.visuals, index);
                }
                if let Some(lights) = storage.lights.get_mut() {
                    lights.replace(p, old, id);
                }
                old
            },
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
    pub fn from_fn(f: impl FnMut(LocalPos) -> BlockId) -> Self {
        Self::dense_from_fn(f).compacted()
    }

    /// Builds cells in storage order as full-width storage, where further bulk edits are
    /// plain stores; [`Chunk::compacted`] then picks the final representation once.
    pub fn dense_from_fn(mut f: impl FnMut(LocalPos) -> BlockId) -> Self {
        let cells = Box::new(std::array::from_fn(|index| {
            f(LocalPos::from_index(index).unwrap_or_default())
        }));
        Self::Dense(Box::new(IndexedStorage::from(cells)))
    }

    /// Moves full-width cells into the smallest representation that holds them.
    #[must_use]
    pub fn compacted(self) -> Self {
        match self {
            // Source colors cannot be reconstructed from the state palette.
            Self::Dense(storage) if storage.visuals.is_none() => {
                storage.data.into()
            },
            other => other,
        }
    }

    /// Reuses emitter positions across workers and block edits without rescanning dense neighbors.
    pub fn light_sources(&self, table: &EmissionTable) -> LightSources<'_> {
        let cache = match self {
            Self::Uniform(id) => {
                return LightSources::Uniform(table.level(*id));
            },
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

    /// Checks whether a cache entry could shrink without scanning individual cells.
    #[must_use]
    pub fn may_compact_for_cache(&self) -> bool {
        match self {
            Self::Uniform(_) => false,
            Self::Paletted(storage) => {
                storage.visuals.is_none() && storage.data.can_narrow()
            },
            Self::Dense(storage) => storage.visuals.is_none(),
        }
    }

    /// Returns a compact cache entry while any in-flight readers retain their original snapshot.
    pub fn compact_for_cache(self: &Arc<Self>) -> Arc<Self> {
        // A painted slice was already compacted before attaching its colors.
        if self.visuals().is_some() {
            return Arc::clone(self);
        }
        let compact = match self.as_ref() {
            Self::Dense(storage) => Self::compact_cells(&storage.data),
            Self::Paletted(storage) => storage.data.narrowed().map(Self::from),
            Self::Uniform(_) => None,
        };
        compact.map_or_else(|| Arc::clone(self), Arc::new)
    }

    /// Selects uniform or palette storage when the dense cells fit either representation.
    fn compact_cells(cells: &[BlockId; Self::VOLUME]) -> Option<Self> {
        let [first, ..] = *cells;
        if cells.iter().all(|id| *id == first) {
            return Some(Self::Uniform(first));
        }
        ChunkPalette::encode(cells).map(Self::from)
    }

    /// Returns whether a resident state satisfies `matches`, probing only live palette entries.
    pub fn any_matching(
        &self,
        mut matches: impl FnMut(BlockId) -> bool,
    ) -> bool {
        match self {
            Self::Uniform(id) => matches(*id),
            Self::Paletted(storage) => storage.data.any_matching(matches),
            Self::Dense(storage) => storage.data.iter().copied().any(matches),
        }
    }

    /// Find the lowest matching cell without walking the remaining layers above it.
    pub fn first_matching(
        &self,
        mut matches: impl FnMut(BlockId) -> bool,
    ) -> Option<LocalPos> {
        let index = match self {
            Self::Uniform(id) => matches(*id).then_some(0),
            Self::Paletted(storage) => storage.data.first_matching(matches),
            Self::Dense(storage) => {
                storage.data.iter().copied().position(matches)
            },
        };
        index.and_then(LocalPos::from_index)
    }

    /// Test only the touching face. A solid face can seal a chunk with an open interior.
    pub fn any_matching_on_face(
        &self,
        side: Face,
        mut matches: impl FnMut(BlockId) -> bool,
    ) -> bool {
        match self {
            Self::Uniform(id) => matches(*id),
            Self::Paletted(storage) => {
                storage.data.any_matching_on_face(side, matches)
            },
            Self::Dense(_) => {
                LocalPos::face(side).any(|p| matches(self.get(p)))
            },
        }
    }

    /// Visits matching cells in storage order, classifying paletted states once per call.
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
            },
            Self::Paletted(storage) => {
                storage.data.for_each_matching(matches, emit)
            },
            Self::Dense(storage) => {
                for (i, &id) in storage.data.iter().enumerate() {
                    if matches(id) {
                        emit(i, id);
                    }
                }
            },
        }
    }

    /// Copies one aligned 32-cell x row into the mesher's scratch buffer.
    pub(crate) fn copy_row(&self, start: usize, out: &mut [BlockId; 32]) {
        match self {
            Self::Uniform(id) => out.fill(*id),
            Self::Paletted(storage) => storage.data.decode(start, out),
            Self::Dense(storage) => {
                if let Some(row) = storage.data.get(start..start + 32) {
                    out.copy_from_slice(row);
                }
            },
        }
    }
}

impl From<ChunkPalette> for Chunk {
    /// A new palette builds its own light index lazily.
    fn from(palette: ChunkPalette) -> Self {
        Self::Paletted(Box::new(IndexedStorage::from(palette)))
    }
}

impl From<Box<[BlockId; Chunk::VOLUME]>> for Chunk {
    /// Keeps an already-filled dense allocation if it cannot fit a local palette.
    fn from(cells: Box<[BlockId; Chunk::VOLUME]>) -> Self {
        Self::compact_cells(&cells).unwrap_or_else(|| {
            Self::Dense(Box::new(IndexedStorage::from(cells)))
        })
    }
}

impl PartialEq for Chunk {
    /// Compares logical cells even when edit history assigned different slots or representations.
    fn eq(&self, other: &Self) -> bool {
        if self.visuals() != other.visuals() {
            return false;
        }
        match (self, other) {
            (Self::Uniform(a), Self::Uniform(b)) => a == b,
            (Self::Dense(a), Self::Dense(b)) => a.data == b.data,
            _ => {
                (0..Self::VOLUME).all(|i| self.at_index(i) == other.at_index(i))
            },
        }
    }
}

impl Eq for Chunk {}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::LocalPos;
    use voxel_block::BlockId;

    /// A host replacement consumes its old cover before later cover-only changes.
    #[test]
    fn snapshot_diff_tracks_both_sparse_planes_in_order() {
        let host = BlockId(1);
        let plant = BlockId(2);
        let [first, removed, added, retained, last] =
            [0, 1, 33, 42, Chunk::VOLUME - 1]
                .map(|i| LocalPos::from_index(i).unwrap());
        let mut before = Chunk::Uniform(host);
        for p in [first, removed, retained, last] {
            before.apply_edit(p, CellEdit::SetOverlay(plant));
        }
        let mut after = before.clone();
        after.set(first, BlockId::AIR);
        after.apply_edit(removed, CellEdit::RemoveOverlay);
        after.apply_edit(added, CellEdit::SetOverlay(plant));
        after.apply_edit(last, CellEdit::SetOverlay(BlockId(3)));
        assert!(after.changes_from(&after).next().is_none());
        assert_eq!(
            after.changes_from(&before).collect::<Vec<_>>(),
            [
                (first, host, BlockId::AIR),
                (removed, host, host),
                (added, host, host),
                (last, host, host),
            ]
        );
    }

    /// The first hit is the lowest y, with z then x breaking ties in every storage width.
    #[test]
    fn first_match_stops_at_the_lowest_opening() {
        let open = BlockId(500);
        let first = LocalPos::new(31, 2, 1).unwrap();
        let later = LocalPos::new(0, 2, 2).unwrap();
        for states in [2, 17, 257] {
            let chunk = Chunk::from_fn(|p| {
                if p == first || p == later || p.as_ivec3().y > 2 {
                    open
                } else {
                    BlockId((p.index() % states) as u16)
                }
            });
            let mut probes = 0;
            let hit = chunk.first_matching(|id| {
                probes += 1;
                id == open
            });
            assert_eq!(hit, Some(first));
            // Packed cells classify live slots, dense cells must stop at the hit itself.
            assert_eq!(
                probes,
                if states > 256 {
                    first.index() + 1
                } else {
                    states + 1
                }
            );
            assert_eq!(chunk.first_matching(|id| id == BlockId(501)), None);
        }
        let uniform = Chunk::Uniform(open);
        assert_eq!(
            uniform.first_matching(|id| id == open),
            Some(LocalPos::default())
        );
        assert_eq!(uniform.first_matching(|id| id == BlockId::AIR), None);
    }

    /// A mixed chunk with a single opening exposes only the faces that opening touches.
    #[test]
    fn face_queries_ignore_openings_elsewhere_in_the_chunk() {
        use voxel_block::Face;
        let rock = BlockId(1);
        let gap = LocalPos::new(31, 0, 19).unwrap();
        for chunk in [
            Chunk::from_fn(|p| if p == gap { BlockId::AIR } else { rock }),
            Chunk::dense_from_fn(
                |p| if p == gap { BlockId::AIR } else { rock },
            ),
        ] {
            for side in Face::ALL {
                assert_eq!(
                    chunk.any_matching_on_face(side, |id| id == BlockId::AIR),
                    matches!(side, Face::East | Face::Down)
                );
            }
        }
        assert!(
            Chunk::Uniform(rock)
                .any_matching_on_face(Face::North, |id| id == rock)
        );
    }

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
        assert!(matches!(chunk.as_ref(), Chunk::Paletted(_)));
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

    /// Full byte palettes preserve edits, row copies and sparse queries even when IDs share low bytes.
    #[test]
    fn byte_palettes_keep_all_256_slots_until_another_live_state_is_added() {
        let id = |slot: usize| BlockId((slot as u16) << 8);
        let mut chunk = Chunk::from_fn(|p| id(p.index() % 256));
        assert!(matches!(chunk, Chunk::Paletted(_)));
        let last = LocalPos::from_index(Chunk::VOLUME - 1).unwrap();
        let mut row = [BlockId::AIR; 32];
        chunk.copy_row(224, &mut row);
        assert_eq!(row, std::array::from_fn(|i| id(224 + i)));
        let mut classified = 0;
        let mut found = Vec::new();
        chunk.for_each_matching(
            |state| {
                classified += 1;
                state == id(255)
            },
            |p, _| found.push(p.index()),
        );
        assert_eq!(classified, 256);
        assert_eq!(
            found,
            (255..Chunk::VOLUME).step_by(256).collect::<Vec<_>>()
        );
        // A genuinely new state exhausts every slot and the previous row must survive expansion.
        assert_eq!(chunk.set(last, BlockId(u16::MAX)), id(255));
        assert!(matches!(chunk, Chunk::Dense(_)));
        chunk.copy_row(224, &mut row);
        assert_eq!(row, std::array::from_fn(|i| id(224 + i)));
        assert_eq!(chunk.get(last), BlockId(u16::MAX));
    }

    /// Replacing the last occurrence in a full byte palette reuses its slot without promoting.
    #[test]
    fn full_byte_palette_reuses_a_singleton_slot() {
        let mut chunk = Chunk::from_fn(|p| BlockId(p.index().min(255) as u16));
        let at = LocalPos::from_index(127).unwrap();
        for next in [310, 40000, u16::MAX] {
            let old = chunk.get(at);
            assert_eq!(chunk.set(at, BlockId(next)), old);
            assert!(matches!(chunk, Chunk::Paletted(_)));
            assert!(!chunk.any_matching(|state| state == old));
            assert!(chunk.any_matching(|state| state == BlockId(next)));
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
        // Grow through the byte tier as well; neither promotion should lose the cached lamp.
        for n in 17..=256 {
            Arc::make_mut(&mut chunk).set(at(n + 1), BlockId(n as u16));
        }
        assert!(matches!(chunk.as_ref(), Chunk::Dense(_)));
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
            Arc::new(Chunk::from_fn(|p| BlockId((p.index() % 257) as u16)));
        assert!(matches!(chunk.as_ref(), Chunk::Dense(_)));
        assert!(Arc::ptr_eq(&chunk.compact_for_cache(), &chunk));
        let snapshot = Arc::clone(&chunk);
        for i in (256..Chunk::VOLUME).step_by(257) {
            Arc::make_mut(&mut chunk)
                .set(LocalPos::from_index(i).unwrap(), BlockId::AIR);
        }
        let cached = chunk.compact_for_cache();
        assert!(matches!(cached.as_ref(), Chunk::Paletted(_)));
        assert_eq!(cached, chunk);
        assert!(Arc::ptr_eq(&cached.compact_for_cache(), &cached));
        assert!(!cached.may_compact_for_cache());

        // Leave holes between the first and the last fifteen live slots before unloading again.
        let mut edited = Arc::clone(&cached);
        for i in 0..Chunk::VOLUME {
            if (1..=240).contains(&(i % 257)) {
                Arc::make_mut(&mut edited)
                    .set(LocalPos::from_index(i).unwrap(), BlockId::AIR);
            }
        }
        assert!(edited.may_compact_for_cache());
        let small = edited.compact_for_cache();
        assert_eq!(small, edited);
        assert!(!Arc::ptr_eq(&small, &edited));
        assert!(!small.may_compact_for_cache());
        assert_eq!(
            snapshot.get(LocalPos::from_index(256).unwrap()),
            BlockId(256)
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
