//! Light sources belonging to one immutable chunk snapshot.

use std::borrow::Cow;
use std::sync::{Arc, Mutex, OnceLock, Weak};

use glam::IVec3;
use voxel_block::{BlockId, EmissionTable};

use crate::{Chunk, LocalPos};

/// Emitting cells in storage order. A uniform chunk needs no position list.
pub enum LightSources<'a> {
    /// All cells emit this level, including zero for dark chunks.
    Uniform(u8),
    /// Pairs of local storage index and nonzero emission.
    Sparse(Cow<'a, [(u16, u8)]>),
    /// A shared sparse index when another pack has already indexed this snapshot.
    Shared(Arc<[(u16, u8)]>),
}

impl LightSources<'_> {
    /// Visits emitters with chunk-local coordinates; empty snapshots cost constant time.
    pub fn for_each(&self, mut visit: impl FnMut(LocalPos, u8)) {
        let cells = match self {
            Self::Uniform(level) => {
                if *level != 0 {
                    for pos in
                        (0..Chunk::VOLUME).filter_map(LocalPos::from_index)
                    {
                        visit(pos, *level);
                    }
                }
                return;
            },
            Self::Sparse(cells) => cells.as_ref(),
            Self::Shared(cells) => cells.as_ref(),
        };
        for &(index, level) in cells {
            if let Some(pos) = LocalPos::from_index(usize::from(index)) {
                visit(pos, level);
            }
        }
    }

    /// Upper bound on incoming light at a chunk-relative cell, accounting for distance to each emitter.
    pub fn level_at(&self, cell: IVec3) -> u8 {
        let remaining = |pos: IVec3, level: u8| {
            let distance =
                (pos.as_i64vec3() - cell.as_i64vec3()).abs().element_sum();
            u8::try_from(i64::from(level) - distance).unwrap_or(0)
        };
        let sources = match self {
            Self::Uniform(0) => return 0,
            Self::Uniform(level) => {
                return remaining(
                    cell.clamp(IVec3::ZERO, IVec3::splat(Chunk::SIZE - 1)),
                    *level,
                );
            },
            Self::Sparse(cells) => cells.as_ref(),
            Self::Shared(cells) => cells.as_ref(),
        };
        sources
            .iter()
            .filter_map(|&(index, level)| {
                let pos = LocalPos::from_index(usize::from(index))?;
                Some(remaining(pos.as_ivec3(), level))
            })
            .max()
            .unwrap_or(0)
    }
}

/// Secondary readers share immutable positions without keeping old content packs alive.
#[derive(Debug)]
struct PackSources {
    pack: Weak<[u8]>,
    cells: Arc<[(u16, u8)]>,
}

/// The first pack borrows its incrementally maintained index without locking or reference counting.
#[derive(Debug)]
pub(crate) struct SourceIndex {
    table: EmissionTable,
    cells: Vec<(u16, u8)>,
    others: OnceLock<Box<Mutex<Vec<PackSources>>>>,
}

impl Clone for SourceIndex {
    /// A copy-on-write snapshot inherits the main index and builds secondary views on demand.
    fn clone(&self) -> Self {
        Self::new(&self.table, self.cells.clone())
    }
}

impl SourceIndex {
    /// Stores the first reader's sparse index with no secondary cache allocation.
    pub(crate) fn new(table: &EmissionTable, cells: Vec<(u16, u8)>) -> Self {
        Self {
            table: table.clone(),
            cells,
            others: OnceLock::new(),
        }
    }

    /// Reuses one index per active content pack. Only cross-pack readers take the lock.
    pub(crate) fn sources(
        &self,
        table: &EmissionTable,
        collect: impl FnOnce() -> Vec<(u16, u8)>,
    ) -> LightSources<'_> {
        if self.table.shares_levels(table) {
            return LightSources::Sparse(Cow::Borrowed(&self.cells));
        }
        let pack = table.weak_levels();
        let mut others = self
            .others
            .get_or_init(Box::default)
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(index) =
            others.iter().find(|index| index.pack.ptr_eq(&pack))
        {
            return LightSources::Shared(Arc::clone(&index.cells));
        }
        others.retain(|index| index.pack.strong_count() != 0);
        let cells: Arc<[_]> = collect().into();
        others.push(PackSources {
            pack,
            cells: Arc::clone(&cells),
        });
        LightSources::Shared(cells)
    }

    /// Amends the sorted sparse list only when the edited cell's emission changes.
    pub(crate) fn replace(
        &mut self,
        pos: LocalPos,
        old: BlockId,
        new: BlockId,
    ) {
        if old == new {
            return;
        }
        // Another pack may change emission even when the primary pack sees both states as dark.
        self.others.take();
        let level = self.table.level(new);
        if self.table.level(old) == level {
            return;
        }
        let index = pos.index() as u16;
        match self.cells.binary_search_by_key(&index, |&(i, _)| i) {
            Ok(i) if level == 0 => {
                self.cells.remove(i);
            },
            Ok(i) => {
                if let Some(source) = self.cells.get_mut(i) {
                    source.1 = level;
                }
            },
            Err(i) => self.cells.insert(i, (index, level)),
        }
    }
}
