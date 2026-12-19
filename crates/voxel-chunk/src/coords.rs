//! Chunk and in-chunk coordinates.

use glam::{IVec3, UVec3};
use voxel_block::Face;

use crate::Chunk;

/// Position of a chunk in chunk units.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub struct ChunkPos(pub IVec3);

// IVec3 uses component-wise comparisons, while persisted chunk batches need a total order.
impl Ord for ChunkPos {
    /// Preserve the lexicographic x, y, z order of serialized chunk coordinates.
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.0.to_array().cmp(&other.0.to_array())
    }
}

impl PartialOrd for ChunkPos {
    /// Use the same total ordering for relational operators and ordered collections.
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl ChunkPos {
    /// Lowest chunk y that holds terrain (block y 0).
    pub const MIN_Y: i32 = 0;
    /// Exclusive top chunk y (block y 1024). Natural terrain stays below 512;
    /// the remaining layers are reserved for player construction.
    pub const MAX_Y: i32 = 32;

    /// Map an in-world layer to its bit in the streaming and occupancy masks.
    #[must_use]
    pub fn layer_bit(self) -> u128 {
        const _: () =
            assert!(ChunkPos::MAX_Y - ChunkPos::MIN_Y <= u128::BITS as i32);
        if (Self::MIN_Y..Self::MAX_Y).contains(&self.0.y) {
            1u128 << (self.0.y - Self::MIN_Y)
        } else {
            0
        }
    }

    /// Minimum Manhattan distance from a chunk-relative cell to the mesh and its sampled border.
    #[must_use]
    #[inline]
    pub fn mesh_sample_distance(cell: IVec3) -> i32 {
        let nearest = cell.clamp(IVec3::NEG_ONE, IVec3::splat(Chunk::SIZE));
        (cell - nearest).abs().element_sum()
    }

    /// Splits a world cell into its chunk and in-chunk position.
    #[must_use]
    pub fn from_world(cell: IVec3) -> (ChunkPos, LocalPos) {
        let size = IVec3::splat(Chunk::SIZE);
        // rem_euclid is always in 0..32, so the conversion is lossless.
        let local = cell.rem_euclid(size).as_uvec3();
        (ChunkPos(cell.div_euclid(size)), LocalPos(local))
    }

    /// World cell of the chunk's minimum corner, which must fit in `i32`.
    #[must_use]
    pub fn origin(self) -> IVec3 {
        self.0 * Chunk::SIZE
    }

    /// Whether all cells lie in the world's vertical and horizontal coordinate ranges.
    #[must_use]
    pub fn in_world(self) -> bool {
        let horizontal = i32::MIN / Chunk::SIZE..=i32::MAX / Chunk::SIZE;
        (Self::MIN_Y..Self::MAX_Y).contains(&self.0.y)
            && horizontal.contains(&self.0.x)
            && horizontal.contains(&self.0.z)
    }

    /// The 26 surrounding chunks with their offsets from this one.
    pub fn neighbors(self) -> impl Iterator<Item = (IVec3, ChunkPos)> {
        (-1..=1)
            .flat_map(|y| {
                (-1..=1).flat_map(move |z| {
                    (-1..=1).map(move |x| IVec3::new(x, y, z))
                })
            })
            .filter(|o| *o != IVec3::ZERO)
            .map(move |o| (o, ChunkPos(self.0 + o)))
    }

    /// Squared distance in chunk units, saturating for unrepresentable world positions.
    #[must_use]
    pub fn distance_sq(self, other: ChunkPos) -> u64 {
        let delta = self.0.as_i64vec3() - other.0.as_i64vec3();
        delta
            .to_array()
            .into_iter()
            .map(|d| d.unsigned_abs().pow(2))
            .fold(0, u64::saturating_add)
    }
}

/// A cell inside a chunk; every component is in `0..32`.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub struct LocalPos(UVec3);

impl LocalPos {
    /// Creates a position, or `None` when a component is out of range.
    #[must_use]
    pub fn new(x: u32, y: u32, z: u32) -> Option<LocalPos> {
        let p = UVec3::new(x, y, z);
        p.cmplt(UVec3::splat(32)).all().then_some(LocalPos(p))
    }

    /// Visit a boundary in storage order. Opposite faces use identical tangential
    /// coordinates so zipping them wraps the fixed axis directly from 31 to 0 or back.
    pub fn face(side: Face) -> impl Iterator<Item = Self> {
        const LAST: u32 = (Chunk::SIZE - 1) as u32;
        let fixed = match side {
            Face::East | Face::Up | Face::South => LAST,
            _ => 0,
        };
        (0..=LAST).flat_map(move |v| {
            (0..=LAST).map(move |u| {
                Self(match side {
                    Face::East | Face::West => UVec3::new(fixed, v, u),
                    Face::Up | Face::Down => UVec3::new(u, fixed, v),
                    Face::North | Face::South => UVec3::new(u, v, fixed),
                })
            })
        })
    }

    /// Visits the six outer faces in storage order, including each edge and corner exactly once.
    pub fn shell() -> impl Iterator<Item = Self> {
        const LAST: u32 = (Chunk::SIZE - 1) as u32;
        (0..=LAST).flat_map(|y| {
            (0..=LAST).flat_map(move |z| {
                // Interior rows contribute only their two end cells.
                let stride = if matches!(y, 0 | LAST) || matches!(z, 0 | LAST) {
                    1
                } else {
                    LAST as usize
                };
                (0..=LAST)
                    .step_by(stride)
                    .map(move |x| Self(UVec3::new(x, y, z)))
            })
        })
    }

    /// Storage index: `x + z * 32 + y * 1024`, so x rows are contiguous.
    #[must_use]
    pub fn index(self) -> usize {
        // Components are below 32, so the index fits easily.
        (self.0.x + self.0.z * 32 + self.0.y * 1024) as usize
    }

    /// Decodes a dense storage index, with x rows grouped by z and then y.
    #[must_use]
    #[inline]
    pub fn from_index(index: usize) -> Option<Self> {
        let edge = Chunk::SIZE as usize;
        (index < Chunk::VOLUME).then(|| {
            Self(UVec3::new(
                (index % edge) as u32,
                (index / (edge * edge)) as u32,
                (index / edge % edge) as u32,
            ))
        })
    }

    /// The position as a signed vector.
    #[must_use]
    pub fn as_ivec3(self) -> IVec3 {
        self.0.as_ivec3()
    }

    /// Offsets of the neighbour chunks that share this cell's faces,
    /// edges or corners: every non-empty combination of the axes on
    /// which the cell touches the chunk boundary (0 to 7 offsets).
    pub fn border_offsets(self) -> impl Iterator<Item = IVec3> {
        let side = |v: u32| match v {
            0 => -1,
            31 => 1,
            _ => 0,
        };
        let s = IVec3::new(side(self.0.x), side(self.0.y), side(self.0.z));
        // A mask bit may only select an axis that touches the boundary,
        // which makes every produced offset distinct without a set.
        let usable = i32::from(s.x != 0)
            | i32::from(s.y != 0) << 1
            | i32::from(s.z != 0) << 2;
        (1..8)
            .filter(move |mask| mask & !usable == 0)
            .map(move |mask| {
                IVec3::new(
                    s.x * (mask & 1),
                    s.y * (mask >> 1 & 1),
                    s.z * (mask >> 2 & 1),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::IVec3;

    #[test]
    fn negative_world_coords_map_to_previous_chunk() {
        let (c, l) = ChunkPos::from_world(IVec3::new(-1, -33, 32));
        assert_eq!(c, ChunkPos(IVec3::new(-1, -2, 1)));
        assert_eq!(l, LocalPos::new(31, 31, 0).unwrap());
        assert_eq!(c.origin() + l.as_ivec3(), IVec3::new(-1, -33, 32));
    }

    #[test]
    fn local_pos_rejects_out_of_range() {
        assert!(LocalPos::new(32, 0, 0).is_none());
        assert_eq!(
            LocalPos::new(1, 2, 3).unwrap().index(),
            1 + 3 * 32 + 2 * 1024
        );
    }

    /// Dense storage indices preserve every axis and reject the end sentinel.
    #[test]
    fn local_pos_decodes_dense_storage_indices() {
        assert_eq!(
            LocalPos::from_index(4 * 1024 + 3 * 32 + 16),
            LocalPos::new(16, 4, 3)
        );
        assert_eq!(
            LocalPos::from_index(Chunk::VOLUME - 1),
            LocalPos::new(31, 31, 31)
        );
        assert_eq!(LocalPos::from_index(Chunk::VOLUME), None);
    }

    #[test]
    fn chunk_y_outside_world_is_not_in_world() {
        // Exercise the upper bound after opening the mountain layers.
        assert!(!ChunkPos(IVec3::new(0, ChunkPos::MAX_Y, 0)).in_world());
        assert!(ChunkPos(IVec3::new(0, ChunkPos::MAX_Y - 1, 0)).in_world());
        assert!(ChunkPos(IVec3::new(0, 0, 0)).in_world());
        assert!(!ChunkPos(IVec3::new(0, -1, 0)).in_world());
    }

    /// Revision 14 worlds span block Y 0..=1023 in 32 chunk layers.
    #[test]
    fn world_spans_zero_to_1023() {
        assert!(ChunkPos::from_world(IVec3::new(0, 1023, 0)).0.in_world());
        assert!(!ChunkPos::from_world(IVec3::new(0, 1024, 0)).0.in_world());
        assert!(!ChunkPos::from_world(IVec3::new(0, -1, 0)).0.in_world());
        assert_eq!(ChunkPos(IVec3::new(0, 31, 0)).layer_bit(), 1u128 << 31);
    }

    /// Only horizontal chunks whose block coordinates fit in i32 are in the world.
    #[test]
    fn horizontal_world_edges_exclude_unrepresentable_chunks() {
        let min = i32::MIN / Chunk::SIZE;
        let max = i32::MAX / Chunk::SIZE;
        for (edge, outside) in [(min, min - 1), (max, max + 1)] {
            assert!(ChunkPos(IVec3::new(edge, 0, edge)).in_world());
            assert!(!ChunkPos(IVec3::new(outside, 0, 0)).in_world());
            assert!(!ChunkPos(IVec3::new(0, 0, outside)).in_world());
        }
    }

    /// Queue ordering retains the full distance between valid world coordinates.
    #[test]
    fn distances_between_world_edges_remain_ordered() {
        let low = ChunkPos::from_world(IVec3::splat(i32::MIN)).0;
        let high = ChunkPos::from_world(IVec3::splat(i32::MAX)).0;
        assert_eq!(low.distance_sq(high), 3 * 134_217_727_u64.pow(2));
    }

    #[test]
    fn has_26_distinct_neighbors() {
        let p = ChunkPos(IVec3::new(5, 0, -3));
        let n: Vec<_> = p.neighbors().collect();
        assert_eq!(n.len(), 26);
        assert!(n.iter().all(|(o, c)| c.0 == p.0 + *o && *o != IVec3::ZERO));
    }

    #[test]
    fn border_offsets_cover_faces_edges_and_corners() {
        let count =
            |x, y, z| LocalPos::new(x, y, z).unwrap().border_offsets().count();
        assert_eq!(count(5, 5, 5), 0);
        assert_eq!(count(0, 5, 5), 1);
        assert_eq!(count(31, 0, 5), 3);
        assert_eq!(count(0, 31, 0), 7);
        let corner: Vec<IVec3> =
            LocalPos::new(31, 0, 31).unwrap().border_offsets().collect();
        assert!(corner.contains(&IVec3::new(1, -1, 1)));
        assert!(corner.iter().all(|o| *o != IVec3::ZERO));
    }

    #[test]
    fn distance_is_squared_chunk_distance() {
        let a = ChunkPos(IVec3::new(1, 2, 3));
        assert_eq!(a.distance_sq(ChunkPos(IVec3::new(4, 2, -1))), 25);
    }
}
