//! Linear replay of the near-to-far order while a camera and its native bins are stable.
use bevy::asset::UntypedAssetId;

/// A terrain mesh asset belongs to a single section for its lifetime. At a fixed eye its distance is
/// therefore constant. Retain the exact native asset sequence to detect visibility and mesh changes.
#[derive(Default)]
pub(super) struct BinOrder {
    native: Vec<UntypedAssetId>,
    ranks: Vec<(u32, usize)>,
    swaps: Vec<(usize, usize)>,
}

impl BinOrder {
    /// Replays a known bin layout without distance lookups or sorting. Native indices break ties.
    #[expect(
        clippy::indexing_slicing,
        reason = "ranks is a permutation of native indices; cycles stay within it"
    )]
    pub(super) fn swaps(
        &mut self,
        assets: impl ExactSizeIterator<Item = UntypedAssetId> + Clone,
        distance: impl Fn(UntypedAssetId) -> u32,
        moved: bool,
    ) -> &[(usize, usize)] {
        if !moved
            && assets.len() == self.native.len()
            && assets.clone().eq(self.native.iter().copied())
        {
            return &self.swaps;
        }
        // Translation invalidates distances, but the same allocations serve both moving
        // and stationary views. Rank ties by native index to preserve Bevy's original order.
        self.native.clear();
        self.ranks.clear();
        self.native.reserve(assets.len());
        self.ranks.reserve(assets.len());
        for (i, id) in assets.enumerate() {
            self.native.push(id);
            self.ranks.push((distance(id), i));
        }
        self.ranks.sort_unstable();
        self.swaps.clear();
        self.swaps.reserve(self.ranks.len().saturating_sub(1));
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

    /// Moving cameras reuse the same ranking and permutation allocations even when every key changes.
    #[test]
    fn moving_views_reuse_sort_storage() {
        let assets = Assets::<Mesh>::default();
        let bins: Vec<_> = (0..32)
            .map(|_| assets.reserve_handle().id().untyped())
            .collect();
        let mut order = BinOrder::default();
        for frame in 0..8 {
            let before = (
                order.native.as_ptr(),
                order.ranks.as_ptr(),
                order.swaps.as_ptr(),
            );
            let key = |id| {
                let i = bins.iter().position(|&b| b == id).unwrap() as u32;
                (i + frame + 1) % 32
            };
            let mut expected = bins.clone();
            expected.sort_by_key(|&id| key(id));
            let mut actual = bins.clone();
            for &(a, b) in order.swaps(bins.iter().copied(), key, true) {
                actual.swap(a, b);
            }
            assert_eq!(actual, expected);
            if frame > 0 {
                assert_eq!(
                    before,
                    (
                        order.native.as_ptr(),
                        order.ranks.as_ptr(),
                        order.swaps.as_ptr()
                    )
                );
            }
        }
    }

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
            let mut actual = bins.clone();
            let key = |id| keys[bins.iter().position(|&v| v == id).unwrap()];
            let mut expected = bins.clone();
            expected.sort_by_key(|&id| key(id));
            for &(i, j) in order.swaps(
                bins.iter().copied(),
                |id| {
                    assert!(
                        !reuse,
                        "a stationary view recomputed a cached distance"
                    );
                    key(id)
                },
                moved,
            ) {
                actual.swap(i, j);
            }
            assert_eq!(actual, expected);
        }
    }
}
