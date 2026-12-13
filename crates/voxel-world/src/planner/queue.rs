//! Lazily advance one layer at a time in each requested column.
use super::AnchorView;
use bevy::prelude::{IVec2, IVec3, Vec3Swizzles};
use std::{
    cmp::Reverse,
    collections::{BinaryHeap, HashMap},
};
use voxel_chunk::ChunkPos;
/// Mesh distance, then squared 3D distance and a deterministic coordinate tie-break.
type Candidate = Reverse<((u64, u64), [i32; 3])>;

/// A pending column holds all its missing layers but has at most one heap entry.
#[derive(Debug, Default)]
pub(super) struct LoadQueue {
    pub(super) missing: HashMap<IVec2, u128>,
    pub(super) nearest: BinaryHeap<Candidate>,
    pub(super) count: usize,
}

impl LoadQueue {
    /// Find the set bit nearest the eye in constant time. A tie goes to the lower layer.
    fn closest(mask: u128, y: i32) -> i32 {
        let target =
            y.clamp(ChunkPos::MIN_Y, ChunkPos::MAX_Y - 1) - ChunkPos::MIN_Y;
        let below = mask & ((1u128 << target) - 1);
        let above = mask ^ below;
        let low = 127 - below.leading_zeros() as i32;
        let high = above.trailing_zeros() as i32;
        let offset =
            if above == 0 || (below != 0 && target - low <= high - target) {
                low
            } else {
                high
            };
        ChunkPos::MIN_Y + offset
    }

    /// Rank one column against all covering anchors, including players at different heights.
    pub(super) fn candidate(
        key: IVec2,
        mask: u128,
        anchors: &[AnchorView],
        radius: i32,
    ) -> Option<Candidate> {
        anchors
            .iter()
            .filter(|a| a.covers(key, radius, 0))
            .map(|view| {
                let anchor = view.center;
                let pos = ChunkPos(IVec3::new(
                    key.x,
                    Self::closest(mask, anchor.0.y),
                    key.y,
                ));
                let dx =
                    u64::from(key.x.abs_diff(anchor.0.x).saturating_sub(1));
                let dz =
                    u64::from(key.y.abs_diff(anchor.0.z).saturating_sub(1));
                (
                    (dx * dx + dz * dz, pos.distance_sq(anchor)),
                    pos.0.to_array(),
                )
            })
            .min()
            .map(Reverse)
    }

    /// Consume a layer exactly once, regardless of client demand or speculative ordering.
    pub(super) fn claim(&mut self, pos: ChunkPos) -> bool {
        let key = pos.0.xz();
        let Some(mask) = self.missing.get_mut(&key) else {
            return false;
        };
        let bit = pos.layer_bit();
        if *mask & bit == 0 {
            return false;
        }
        *mask &= !bit;
        if *mask == 0 {
            self.missing.remove(&key);
        }
        self.count -= 1;
        true
    }

    /// Advance just the consumed column. Demand may already have filled the candidate layer.
    pub(super) fn pop(
        &mut self,
        anchors: &[AnchorView],
        radius: i32,
    ) -> Option<ChunkPos> {
        while let Some(Reverse((_, xyz))) = self.nearest.pop() {
            let pos = ChunkPos(IVec3::from_array(xyz));
            let key = pos.0.xz();
            let claimed = self.claim(pos);
            if let Some(&mask) = self.missing.get(&key)
                && let Some(next) = Self::candidate(key, mask, anchors, radius)
            {
                self.nearest.push(next);
            }
            if claimed {
                return Some(pos);
            }
        }
        None
    }
}
