//! Shared presentation data for a horizontal 32 × 32 stack, independent of terrain generation.
use crate::Chunk;
use serde::Deserialize;

/// Declare each wire ID exactly once. Keep the list dense, ordered and append-only.
macro_rules! biomes {
    ($first:ident = $zero:literal, $($kind:ident = $id:literal,)+) => {
        #[derive(Clone,Copy,Debug,Default,Eq,PartialEq,Hash,Ord,PartialOrd,Deserialize)]
        #[serde(rename_all = "snake_case")]
        #[repr(u8)]
        pub enum Biome {
            #[default]
            $first=$zero,
            $($kind=$id,)+
        }

        impl Biome {
            /// Palette and wire order are identical for all registered biomes.
            pub const ALL:[Self; [$zero,$($id,)+].len()] = [Self::$first,$(Self::$kind,)+];
        }

        const _: () = {
            let mut index = 0;
            let mut remaining = Biome::ALL.as_slice();
            while let Some((kind, tail)) = remaining.split_first() {
                assert!(*kind as usize == index);
                remaining = tail;
                index += 1;
            }
        };
    };
}

biomes! {
    Plains = 0,
    Forest = 1,
    Desert = 2,
    Snowy = 3,
    IceCap = 4,
    Taiga = 5,
    Tundra = 6,
    MixedForest = 7,
    Meadow = 8,
    Rainforest = 9,
    Savanna = 10,
    Badlands = 11,
    RedCanyon = 12,
    Swamp = 13,
    Wetland = 14,
    RiverValley = 15,
    Lake = 16,
    ShallowOcean = 17,
    DeepOcean = 18,
    CoralReef = 19,
    Beach = 20,
    AlpineMeadow = 21,
    RockyMountain = 22,
    Glacier = 23,
}

impl TryFrom<u8> for Biome {
    type Error = &'static str;
    /// Reject unknown biomes before accepting a network baseline.
    fn try_from(code: u8) -> Result<Self, Self::Error> {
        Self::ALL
            .get(usize::from(code))
            .copied()
            .ok_or("unknown biome")
    }
}

/// Exact biome classifications shared by simulation and rendering. Palette
/// colors are loaded once for the world, never duplicated per column.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BiomeTile {
    pub cells: [Biome; Self::CELLS],
}

impl BiomeTile {
    /// One ID per block column in row-major order.
    pub const SIDE: usize = Chunk::SIZE as usize;
    pub const CELLS: usize = Self::SIDE * Self::SIDE;

    /// Sample this tile using world coordinates after the caller resolves its owning column.
    #[must_use]
    pub fn at(&self, x: i32, z: i32) -> Biome {
        let i =
            x.rem_euclid(Chunk::SIZE) + Chunk::SIZE * z.rem_euclid(Chunk::SIZE);
        *self
            .cells
            .get(i.cast_unsigned() as usize)
            .expect("in-tile coordinates")
    }

    /// Only an interior cell can prove that its eight neighbours share the
    /// same colour. The next tile may still be loading at a column edge.
    #[must_use]
    pub fn uniform_around(&self, x: i32, z: i32) -> bool {
        let interior = 1..Chunk::SIZE - 1;
        if !interior.contains(&x) || !interior.contains(&z) {
            return false;
        }
        let row = [self.at(x, z); 3];
        let start = ((z - 1) * Chunk::SIZE + x - 1).cast_unsigned() as usize;
        [start, start + Self::SIDE, start + 2 * Self::SIDE]
            .into_iter()
            .all(|i| self.cells.get(i..i + 3) == Some(row.as_slice()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    /// Reordering a biome must never change an existing packet silently.
    #[test]
    fn all_indices_round_trip() {
        for biome in Biome::ALL {
            assert_eq!(Biome::try_from(biome as u8), Ok(biome));
        }
        Biome::try_from(255).expect_err("unknown biome");
    }
}

/// A bounded history lets independent consumers update only affected columns.
#[derive(Clone, Debug, Default)]
pub struct BiomeChanges {
    revision: u64,
    keys: std::collections::VecDeque<glam::IVec2>,
}

impl BiomeChanges {
    /// One full 32 by 32 texture window is enough history for a normal streaming burst.
    const HISTORY: usize = 1024;

    /// Record an arrival or eviction once, independent of the stack's layer count.
    pub fn record(&mut self, key: glam::IVec2) {
        if self.keys.len() == Self::HISTORY {
            self.keys.pop_front();
        }
        self.keys.push_back(key);
        self.revision = self.revision.wrapping_add(1);
    }

    /// Cursor for the next incremental read.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Fall back to a full refresh if the reader missed more than the retained history.
    pub fn since(
        &self,
        cursor: u64,
    ) -> Option<impl Iterator<Item = glam::IVec2> + '_> {
        let n = usize::try_from(self.revision.wrapping_sub(cursor)).ok()?;
        let start = self.keys.len().checked_sub(n)?;
        Some(self.keys.range(start..).copied())
    }
}
