//! Compact water bounds for unordered optical depth or front-to-back mixed-light traversal.

use voxel_block::Aabb;
use voxel_mesh::WaterVolume;

/// Each node uses two vec4 slots. The scene-wide lighting mode determines its routing.
pub(super) struct WaterTree {
    pub(super) nodes: Vec<[f32; 8]>,
    pub(super) uniform_light: u32,
}

impl From<Vec<WaterVolume>> for WaterTree {
    /// Packs a median BVH for uniform water, or spatially disjoint branches for ordered scattering.
    fn from(mut boxes: Vec<WaterVolume>) -> Self {
        let uniform_light = boxes
            .first()
            .filter(|first| boxes.iter().all(|v| v.light == first.light))
            .map_or(0, Self::leaf_code);
        let mut tree = Self {
            nodes: Vec::with_capacity(
                boxes.len().saturating_mul(2).saturating_sub(1),
            ),
            uniform_light,
        };
        tree.append(&mut boxes, 0);
        tree
    }
}

impl WaterTree {
    // Leaf codes occupy 1..=256. The low two bits of a branch identify its splitting axis.
    const BRANCH: u32 = 512;

    /// Encodes both incident light channels while reserving zero for a uniform BVH branch.
    fn leaf_code(volume: &WaterVolume) -> u32 {
        1 + u32::from(u8::from(volume.light))
    }

    /// Emits tight bounds in preorder. Uniform nodes skip to their end; ordered nodes link to their parent.
    #[expect(
        clippy::indexing_slicing,
        reason = "the node slot is reserved before emitting its children"
    )]
    fn append(&mut self, boxes: &mut [WaterVolume], parent: u32) {
        let Some((first, rest)) = boxes.split_first() else {
            return;
        };
        let bounds = rest.iter().fold(first.bounds, |a, b| a.union(&b.bounds));
        let index = self.nodes.len();
        let id =
            u32::try_from(index).expect("water tree exceeds GPU address space");
        self.nodes.push([0.; 8]);
        let tag = if let [volume] = boxes {
            Self::leaf_code(volume)
        } else if self.uniform_light != 0 {
            let axis = (bounds.max - bounds.min).max_position();
            let center =
                |v: &WaterVolume| v.bounds.min[axis] + v.bounds.max[axis];
            let mid = boxes.len() / 2;
            boxes.select_nth_unstable_by(mid, |a, b| {
                center(a).total_cmp(&center(b))
            });
            let (left, right) = boxes.split_at_mut(mid);
            self.append(left, id);
            self.append(right, id);
            0
        } else {
            self.partition(boxes, bounds, id)
        };
        let link = if self.uniform_light == 0 {
            parent
        } else {
            u32::try_from(self.nodes.len())
                .expect("water tree exceeds GPU address space")
        };
        let [x, y, z] = bounds.min.to_array();
        let [u, v, w] = bounds.max.to_array();
        self.nodes[index] =
            [x, y, z, f32::from_bits(link), u, v, w, f32::from_bits(tag)];
    }

    /// Splits on an existing box edge; only boxes crossing the plane need extra leaf storage.
    #[expect(
        clippy::indexing_slicing,
        reason = "the partition cursor stays inside the current slice"
    )]
    fn partition(
        &mut self,
        boxes: &mut [WaterVolume],
        bounds: Aabb,
        parent: u32,
    ) -> u32 {
        let max_min = boxes.iter().fold(bounds.min, |v, b| v.max(b.bounds.min));
        let axis = (max_min - bounds.min).max_position();
        let low = bounds.min[axis];
        let high = max_min[axis];
        let mid = low * 0.5 + high * 0.5;
        let plane = boxes
            .iter()
            .map(|b| b.bounds.min[axis])
            .filter(|&x| x > low && x >= mid)
            .fold(high, f32::min);
        let mut count = 0;
        for i in 0..boxes.len() {
            if boxes[i].bounds.min[axis] < plane {
                boxes.swap(i, count);
                count += 1;
            }
        }
        // Equal lower corners occur only for overlapping or zero-volume input boxes.
        // A count split still terminates for those manually supplied regions.
        let tied = count == 0;
        if tied {
            count = boxes.len() / 2;
        }
        let (left, right) = boxes.split_at_mut(count);
        let mut crossing = Vec::new();
        if !tied {
            for b in &mut *left {
                if b.bounds.max[axis] > plane {
                    let mut upper = *b;
                    b.bounds.max[axis] = plane;
                    upper.bounds.min[axis] = plane;
                    crossing.push(upper);
                }
            }
        }
        self.append(left, parent);
        let right_id = u32::try_from(self.nodes.len())
            .expect("water tree exceeds GPU address space");
        if crossing.is_empty() {
            self.append(right, parent);
        } else {
            crossing.extend_from_slice(right);
            self.append(&mut crossing, parent);
        }
        Self::BRANCH + right_id * 4 + axis as u32
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use voxel_block::Aabb;

    /// A branch that cuts through a long lit box must split its volume at the plane.
    #[test]
    fn mixed_branches_separate_space_without_changing_optical_volume() {
        use bevy::math::Vec3;
        use voxel_mesh::LightLevels;
        let volume = |min: [f32; 3], max: [f32; 3], lamp| WaterVolume {
            bounds: Aabb {
                min: min.into(),
                max: max.into(),
            },
            light: LightLevels::new(0, lamp),
        };
        let boxes = vec![
            volume([0., 0., 0.], [10., 1., 1.], 4),
            volume([3., 1., 0.], [4., 2., 1.], 8),
            volume([8., 1., 0.], [9., 2., 1.], 15),
        ];
        let tree = WaterTree::from(boxes.clone());
        let mut volumes = [0.; 257];
        for (i, node) in tree.nodes.iter().enumerate() {
            let tag = node[7].to_bits();
            if tag < WaterTree::BRANCH {
                let size = Vec3::new(
                    node[4] - node[0],
                    node[5] - node[1],
                    node[6] - node[2],
                );
                volumes[tag as usize] += size.element_product();
            } else {
                let axis = (tag & 3) as usize;
                let right = ((tag - WaterTree::BRANCH) >> 2) as usize;
                assert!(tree.nodes[i + 1][4 + axis] <= tree.nodes[right][axis]);
                for child in [i + 1, right] {
                    assert_eq!(tree.nodes[child][3].to_bits() as usize, i);
                }
            }
        }
        for b in boxes {
            assert_eq!(
                volumes[WaterTree::leaf_code(&b) as usize],
                (b.bounds.max - b.bounds.min).element_product()
            );
        }
    }

    /// Dry scenes have no nodes; a single degenerate box still occupies one exact leaf.
    #[test]
    fn empty_and_singleton_trees() {
        assert!(WaterTree::from(Vec::new()).nodes.is_empty());
        let point = [-4.0, 7.875, 32.0].into();
        let nodes = WaterTree::from(vec![
            Aabb {
                min: point,
                max: point,
            }
            .into(),
        ]);
        let [leaf] = nodes.nodes.as_slice() else {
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
        let nodes = WaterTree::from(vec![Aabb::FULL.into(); 5]);
        let routing: Vec<_> = nodes
            .nodes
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
        let nodes = WaterTree::from(vec![
            higher.into(),
            near.into(),
            far.into(),
            lower.into(),
        ]);
        let expected = [
            (from([-4.0, -2.0, -16.0], [5.0, 4.0, 18.0]), 7, 0),
            (from([2.0, -2.0, -16.0], [5.0, 2.0, -7.0]), 4, 0),
            (near, 3, 1),
            (lower, 4, 1),
            (from([-4.0, -1.0, 8.0], [1.0, 4.0, 18.0]), 7, 0),
            (higher, 6, 1),
            (far, 7, 1),
        ];
        let nodes = nodes.nodes;
        assert_eq!(nodes.len(), expected.len());
        for ([x, y, z, skip, u, v, w, leaf], (bounds, past, flag)) in
            nodes.into_iter().zip(expected)
        {
            assert_eq!(bounds, from([x, y, z], [u, v, w]));
            assert_eq!((skip.to_bits(), leaf.to_bits()), (past, flag));
        }
    }
}
