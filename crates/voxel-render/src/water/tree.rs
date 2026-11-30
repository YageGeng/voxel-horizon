//! Depth-first bounds and escape indices for stackless traversal of world-space water boxes.

use voxel_block::Aabb;

/// Accumulates the node pairs of vec4s consumed by the water shader.
pub(super) struct WaterTree {
    nodes: Vec<[f32; 8]>,
}

impl WaterTree {
    /// Packs one leaf per input box, leaving an empty scene without a root.
    pub(super) fn build(mut boxes: Vec<Aabb>) -> Vec<[f32; 8]> {
        let mut tree = Self {
            nodes: Vec::with_capacity(
                boxes.len().saturating_mul(2).saturating_sub(1),
            ),
        };
        tree.append(&mut boxes);
        tree.nodes
    }

    /// Emits a parent followed by its two median partitions in traversal order.
    fn append(&mut self, boxes: &mut [Aabb]) {
        let Some(bounds) = boxes.iter().copied().reduce(|a, b| a.union(&b))
        else {
            return;
        };
        // A binary subtree with n leaves has exactly 2n - 1 nodes, including its root.
        let end = self.nodes.len() + boxes.len() * 2 - 1;
        let leaf = boxes.len() == 1;
        let [x, y, z] = bounds.min.to_array();
        let [u, v, w] = bounds.max.to_array();
        self.nodes.push([
            x,
            y,
            z,
            f32::from_bits(
                u32::try_from(end)
                    .expect("water tree exceeds GPU address space"),
            ),
            u,
            v,
            w,
            f32::from_bits(u32::from(leaf)),
        ]);
        if !leaf {
            // Comparing twice the center avoids division while keeping differently sized boxes spatially ordered.
            let axis = (bounds.max - bounds.min).max_position();
            let center = |b: &Aabb| b.min[axis] + b.max[axis];
            let middle = boxes.len() / 2;
            boxes.select_nth_unstable_by(middle, |a, b| {
                center(a).total_cmp(&center(b))
            });
            let (left, right) = boxes.split_at_mut(middle);
            self.append(left);
            self.append(right);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Dry scenes have no nodes; a single degenerate box still occupies one exact leaf.
    #[test]
    fn empty_and_singleton_trees() {
        assert!(WaterTree::build(Vec::new()).is_empty());
        let point = [-4.0, 7.875, 32.0].into();
        let nodes = WaterTree::build(vec![Aabb {
            min: point,
            max: point,
        }]);
        let [leaf] = nodes.as_slice() else {
            panic!("expected a single leaf");
        };
        assert_eq!(
            leaf.map(f32::to_bits),
            [
                point.x.to_bits(),
                point.y.to_bits(),
                point.z.to_bits(),
                1,
                point.x.to_bits(),
                point.y.to_bits(),
                point.z.to_bits(),
                1,
            ]
        );
    }

    /// Tied centers still split by count and both children escape past their own subtree.
    #[test]
    fn identical_bounds_remain_balanced() {
        let nodes = WaterTree::build(vec![Aabb::FULL; 5]);
        let routing: Vec<_> = nodes
            .iter()
            .map(|n| (n[3].to_bits(), n[7].to_bits()))
            .collect();
        assert_eq!(
            routing,
            [
                (9, 0),
                (4, 0),
                (3, 1),
                (4, 1),
                (9, 0),
                (6, 1),
                (9, 0),
                (8, 1),
                (9, 1)
            ]
        );
    }

    /// A miss on either branch skips its descendants; each internal bound is their tight union.
    #[test]
    fn shuffled_boxes_split_on_the_longest_axis() {
        let from = |min: [f32; 3], max: [f32; 3]| Aabb {
            min: min.into(),
            max: max.into(),
        };
        // Vary x opposite to z so accidentally splitting the longer z extent along x is visible.
        let near = from([4.0, -2.0, -16.0], [5.0, -1.125, -15.0]);
        let lower = from([2.0, 0.0, -8.0], [3.0, 2.0, -7.0]);
        let higher = from([0.0, -1.0, 8.0], [1.0, 3.0, 9.0]);
        let far = from([-4.0, 2.0, 16.0], [-2.0, 4.0, 18.0]);
        let nodes = WaterTree::build(vec![higher, near, far, lower]);
        let expected = [
            (from([-4.0, -2.0, -16.0], [5.0, 4.0, 18.0]), 7, 0),
            (from([2.0, -2.0, -16.0], [5.0, 2.0, -7.0]), 4, 0),
            (near, 3, 1),
            (lower, 4, 1),
            (from([-4.0, -1.0, 8.0], [1.0, 4.0, 18.0]), 7, 0),
            (higher, 6, 1),
            (far, 7, 1),
        ];
        assert_eq!(nodes.len(), expected.len());
        for ([x, y, z, skip, u, v, w, leaf], (bounds, past, flag)) in
            nodes.into_iter().zip(expected)
        {
            assert_eq!(bounds, from([x, y, z], [u, v, w]));
            assert_eq!((skip.to_bits(), leaf.to_bits()), (past, flag));
        }
    }
}
