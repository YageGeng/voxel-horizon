//! Linear replay of the near-to-far order while a camera and its native bins are stable.
use bevy::asset::UntypedAssetId;

/// A solid mesh asset belongs to a single section for its lifetime. At a fixed eye its distance is
/// therefore constant. Retain the exact native asset sequence to detect visibility and mesh changes.
#[derive(Default)]
pub(super) struct BinOrder {
    native: Vec<UntypedAssetId>,
    ranks: Vec<(u32, usize)>,
    swaps: Vec<(usize, usize)>,
}

impl BinOrder {
    /// Distances need to be measured again after camera translation, even if all assets survive.
    pub(super) fn invalidate(&mut self) {
        self.native.clear();
        self.swaps.clear();
    }

    /// Replays a known bin layout without distance lookups or sorting. Native indices break ties.
    #[expect(
        clippy::indexing_slicing,
        reason = "ranks is a permutation of native indices; cycles stay within it"
    )]
    pub(super) fn swaps(
        &mut self,
        assets: impl ExactSizeIterator<Item = UntypedAssetId> + Clone,
        distance: impl Fn(UntypedAssetId) -> u32,
    ) -> &[(usize, usize)] {
        if assets.len() == self.native.len()
            && assets.clone().eq(self.native.iter().copied())
        {
            return &self.swaps;
        }
        self.native.clear();
        self.native.extend(assets);
        self.ranks.clear();
        self.ranks.extend(
            self.native
                .iter()
                .enumerate()
                .map(|(i, &id)| (distance(id), i)),
        );
        self.ranks.sort_unstable();
        self.swaps.clear();
        // Consume each cycle in the destination-to-source permutation. Replacing the source with its
        // own index marks it visited, so only the k - 1 effective swaps of a k-cycle are recorded.
        for start in 0..self.ranks.len() {
            let mut i = start;
            loop {
                let next = std::mem::replace(&mut self.ranks[i].1, i);
                if next == start {
                    break;
                }
                self.swaps.push((i, next));
                i = next;
            }
        }
        &self.swaps
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::prelude::{Assets, Mesh};

    /// Stable layouts require no lookups. Moving, replacing or reordering bins must match a fresh stable sort.
    #[test]
    fn cached_swaps_follow_changes_to_distances_and_membership() {
        let assets = Assets::<Mesh>::default();
        let [a, b, c, d, e] =
            std::array::from_fn(|_| assets.reserve_handle().id().untyped());
        let mut order = BinOrder::default();
        for (bins, keys, moved, reuse) in [
            (
                vec![a, b, c, d, e],
                vec![9, 2, 7, 2, u32::MAX],
                false,
                false,
            ),
            (vec![a, b, c, d, e], vec![9, 2, 7, 2, u32::MAX], false, true),
            (vec![a, b, c, d, e], vec![1, 6, 1, 0, 7], true, false),
            (vec![e, b, c, d, a], vec![7, 6, 1, 0, 1], false, false),
            (vec![d, a], vec![0, 1], false, false),
            (vec![], vec![], false, false),
        ] {
            if moved {
                order.invalidate();
            }
            let mut actual = bins.clone();
            let key = |id| keys[bins.iter().position(|&v| v == id).unwrap()];
            let mut expected = bins.clone();
            expected.sort_by_key(|&id| key(id));
            for &(i, j) in order.swaps(bins.iter().copied(), |id| {
                assert!(
                    !reuse,
                    "a stationary view recomputed a cached distance"
                );
                key(id)
            }) {
                actual.swap(i, j);
            }
            assert_eq!(actual, expected);
        }
    }
}
