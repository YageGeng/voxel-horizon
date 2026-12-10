//! Directional index spans over one immutable set of terrain vertex attributes.
use super::MeshBuffersExt;
use bevy::{asset::RenderAssetUsages, mesh::Mesh, prelude::Vec3};
use std::ops::Range;
use voxel_block::Face;
use voxel_mesh::{MeshBuffers, PackedVertex};

/// Axis directions present in a draw. A tilted face always requires submission.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct FaceDirections(u8);

impl From<Face> for FaceDirections {
    /// Encodes an authored axis direction in the same order as the vector comparison masks.
    fn from(side: Face) -> Self {
        // Low three bits are +X/+Y/+Z; the next three are the corresponding negative axes.
        Self(match side {
            Face::East => 1,
            Face::Up => 2,
            Face::South => 4,
            Face::West => 8,
            Face::Down => 16,
            Face::North => 32,
        })
    }
}

impl From<[f32; 3]> for FaceDirections {
    /// Classifies a triangle's geometric winding; tilted and degenerate triangles stay conservative.
    fn from(normal: [f32; 3]) -> Self {
        match normal {
            [x, 0., 0.] if x > 0. => Face::East.into(),
            [0., y, 0.] if y > 0. => Face::Up.into(),
            [0., 0., z] if z > 0. => Face::South.into(),
            [x, 0., 0.] if x < 0. => Face::West.into(),
            [0., y, 0.] if y < 0. => Face::Down.into(),
            [0., 0., z] if z < 0. => Face::North.into(),
            _ => Self::UNCLASSIFIED,
        }
    }
}

impl FaceDirections {
    const UNCLASSIFIED: Self = Self(1 << 6);

    /// Reads both triangle windings for either baked AO diagonal; other topology keeps the entire mesh.
    fn winding(mut corners: [Vec3; 4], triangle: [u32; 6]) -> Option<Self> {
        match triangle {
            [0, 1, 2, 0, 2, 3] => {},
            [0, 1, 3, 1, 2, 3] => corners.rotate_left(1),
            _ => return None,
        }
        let [a, b, c, d] = corners;
        let diagonal = c - a;
        let first = Self::from((b - a).cross(diagonal).to_array());
        let second = Self::from(diagonal.cross(d - a).to_array());
        Some(Self(first.0 | second.0))
    }

    /// Directions that are back-facing everywhere in these bounds for a perspective eye.
    #[must_use]
    pub fn behind(eye: Vec3, min: Vec3, max: Vec3) -> Self {
        // Keep coplanar faces and allow for rounding differences between camera and mesh transforms.
        let pad = Vec3::splat(0.001);
        let positive = eye.cmplt(min - pad).bitmask();
        let negative = eye.cmpgt(max + pad).bitmask();
        Self((positive | (negative << 3)) as u8)
    }

    /// Opposed directions, a tilted face or an empty mask cannot be discarded as a group.
    fn cullable(self) -> Option<Self> {
        (self.0 != 0
            && self.0 < Self::UNCLASSIFIED.0
            && (self.0 & (self.0 >> 3)) == 0)
            .then_some(self)
    }

    /// True only when every direction in a nonempty draw is proven back-facing.
    #[must_use]
    pub fn hides(self, group: Self) -> bool {
        group.0 != 0 && group.0 & !self.0 == 0
    }
}

/// The index boundaries and direction of each contiguous segment in one terrain mesh.
#[derive(Clone, Copy, Debug)]
pub struct FaceRanges {
    ends: [u32; 7],
    directions: [FaceDirections; 7],
}

/// Consecutive visible segments coalesce into at most four runs among seven segments.
#[derive(Clone, Default, Debug, PartialEq, Eq)]
pub struct IndexRuns {
    spans: [Range<u32>; 4],
    len: usize,
}

impl IndexRuns {
    /// Returns exactly the nonempty ranges to submit in the main perspective view.
    pub fn iter(&self) -> impl Iterator<Item = Range<u32>> + '_ {
        self.spans.iter().take(self.len).cloned()
    }
}

impl FaceRanges {
    /// Collects adjacent visible segments without allocating or modifying the mesh.
    #[expect(
        clippy::indexing_slicing,
        reason = "seven segments can form at most four disjoint visible runs"
    )]
    pub fn visible(&self, hidden: FaceDirections) -> IndexRuns {
        let mut result = IndexRuns::default();
        let mut start = 0;
        let mut open = None;
        for (&end, &facing) in self.ends.iter().zip(&self.directions) {
            if end == start {
                continue;
            }
            if hidden.hides(facing) {
                if let Some(first) = open.take() {
                    result.spans[result.len] = first..start;
                    result.len += 1;
                }
            } else {
                open.get_or_insert(start);
            }
            start = end;
        }
        if let Some(first) = open {
            result.spans[result.len] = first..start;
            result.len += 1;
        }
        result
    }

    /// Reorders only the index stream. Each face retains its winding, AO diagonal and original vertices.
    #[expect(
        clippy::indexing_slicing,
        reason = "seven bounded direction bins; cursors partition the original index count"
    )]
    fn arrange(
        buffers: &mut MeshBuffers,
        preferred: FaceDirections,
    ) -> Option<Self> {
        let (quads, tail) = buffers.vertices().as_chunks::<4>();
        let (triangles, remainder) = buffers.indices.as_chunks::<6>();
        if quads.len() < TerrainFaces::MIN_QUADS
            || !buffers.quad_centers.is_empty()
            || !tail.is_empty()
            || !remainder.is_empty()
            || triangles.len() != quads.len()
            || u32::try_from(buffers.indices.len()).is_err()
        {
            return None;
        }
        let mut counts = [0u32; 7];
        let mut source_ends = [0u32; 7];
        let mut bins = Vec::with_capacity(quads.len());
        for (i, (quad, triangles)) in quads.iter().zip(triangles).enumerate() {
            let facing = FaceDirections::winding(
                quad.map(PackedVertex::decode_position),
                triangles.map(|v| v.wrapping_sub((4 * i) as u32)),
            )?;
            let bin = if facing.0.is_power_of_two() {
                facing.0.trailing_zeros() as usize
            } else {
                6
            };
            counts[bin] += 6;
            source_ends[bin] = (i as u32 + 1) * 6;
            bins.push(bin as u8);
        }
        if counts[6] as usize == buffers.indices.len() {
            return None;
        }
        let mut order = [6u8, 0, 1, 2, 3, 4, 5];
        // Packing the build-time visible directions together usually leaves one draw at the initial eye.
        order.sort_by_key(|bin| preferred.hides(FaceDirections(1 << bin)));
        let mut cursor = [0usize; 7];
        let mut total = 0;
        let mut packed = true;
        let ends = order.map(|bin| {
            let bin = bin as usize;
            cursor[bin] = total as usize;
            total += counts[bin];
            // Matching every occupied bin's last index proves the full stream is already in order.
            packed &= counts[bin] == 0 || source_ends[bin] == total;
            total
        });
        if !packed {
            let mut indices = vec![0; buffers.indices.len()];
            for (&bin, src) in bins.iter().zip(triangles) {
                let dst = &mut cursor[bin as usize];
                indices[*dst..*dst + 6].copy_from_slice(src);
                *dst += 6;
            }
            buffers.indices = indices;
        }
        Some(Self {
            ends,
            directions: order.map(|bin| FaceDirections(1 << bin)),
        })
    }
}

/// Solid terrain shares one compressed vertex buffer and optional directional index ranges.
#[derive(typed_builder::TypedBuilder)]
pub struct TerrainFaces {
    /// Complete mesh, also used by shadows and other cameras.
    pub primary: Mesh,
    /// Directions that can be rejected together for the entire mesh.
    #[builder(default)]
    pub primary_directions: Option<FaceDirections>,
    /// Additional geometry for callers supplying separate meshes.
    #[builder(default)]
    pub additional: Option<(FaceDirections, Mesh)>,
    /// Main-pass index segments in the primary mesh.
    #[builder(default)]
    pub ranges: Option<FaceRanges>,
}

impl From<Mesh> for TerrainFaces {
    /// Leaves externally supplied meshes in their original drawing order.
    fn from(primary: Mesh) -> Self {
        Self::builder().primary(primary).build()
    }
}

impl TerrainFaces {
    /// Small meshes keep their original draw to avoid extra command encoding.
    pub(super) const MIN_QUADS: usize = 256;

    /// Creates one mesh and its optional view-dependent index ranges on the meshing worker.
    pub fn new(mut buffers: MeshBuffers, preferred: FaceDirections) -> Self {
        let ranges = FaceRanges::arrange(&mut buffers, preferred);
        let primary_directions = ranges.and_then(|r| {
            let mut all = 0;
            let mut start = 0;
            for (end, facing) in r.ends.into_iter().zip(r.directions) {
                if end > start {
                    all |= facing.0;
                }
                start = end;
            }
            FaceDirections(all).cullable()
        });
        Self::builder()
            .primary(buffers.into_mesh(RenderAssetUsages::RENDER_WORLD))
            .primary_directions(primary_directions)
            .ranges(ranges)
            .build()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A multi-direction mesh already in draw order must keep the original index allocation.
    #[test]
    fn packed_directions_reuse_the_index_allocation() {
        let half = TerrainFaces::MIN_QUADS / 2;
        let mut buffers = MeshBuffers::with_quad_capacity(2 * half);
        for (q, corners) in [
            [Vec3::ZERO, Vec3::X, Vec3::X + Vec3::Y, Vec3::Y],
            [Vec3::ZERO, Vec3::Y, Vec3::Y + Vec3::X, Vec3::X],
        ]
        .into_iter()
        .flat_map(|quad| std::iter::repeat_n(quad, half))
        .enumerate()
        {
            for position in corners {
                buffers
                    .push(PackedVertex::builder().position(position).build());
            }
            buffers
                .indices
                .extend([0, 1, 2, 0, 2, 3].map(|i| 4 * q as u32 + i));
        }
        let allocation = buffers.indices.as_ptr();
        let ranges =
            FaceRanges::arrange(&mut buffers, Face::North.into()).unwrap();
        assert_eq!(buffers.indices.as_ptr(), allocation);
        assert_eq!(
            ranges
                .visible(Face::North.into())
                .iter()
                .collect::<Vec<_>>(),
            vec![0..(6 * half) as u32]
        );
        assert!(
            buffers
                .indices
                .as_chunks::<6>()
                .0
                .iter()
                .enumerate()
                .all(|(q, group)| group[0] == 4 * q as u32)
        );
    }

    /// A direction mask may expose four nonadjacent runs; empty slices never interrupt adjacent ranges.
    #[test]
    fn ranges_cover_exactly_the_visible_indices_for_every_mask() {
        for lengths in [[6, 12, 6, 6, 6, 12, 6], [6, 0, 0, 12, 6, 0, 6]] {
            let mut total = 0;
            let ranges = FaceRanges {
                ends: lengths.map(|n| {
                    total += n;
                    total
                }),
                directions: std::array::from_fn(|i| FaceDirections(1 << i)),
            };
            for mask in 0..64 {
                let runs: Vec<_> =
                    ranges.visible(FaceDirections(mask)).iter().collect();
                assert!(
                    runs.array_windows::<2>().all(|[a, b]| a.end < b.start)
                );
                let mut start = 0;
                let expected =
                    ranges.ends.into_iter().enumerate().flat_map(|(i, end)| {
                        let range = start..end;
                        start = end;
                        range.filter(move |_| mask & (1 << i) == 0)
                    });
                assert!(runs.into_iter().flatten().eq(expected));
            }
        }
    }

    /// Moving past just one face plane must restore a group built for a previously distant octant.
    #[test]
    fn a_draw_is_hidden_only_while_all_its_directions_are_hidden() {
        let min = Vec3::ZERO;
        let max = Vec3::splat(32.);
        let octant = FaceDirections::behind(Vec3::new(50., -5., 4.), min, max);
        assert!(octant.hides(Face::West.into()));
        assert!(octant.hides(Face::Up.into()));
        assert!(!octant.hides(Face::Down.into()));
        assert!(!octant.hides(Face::North.into()));
        assert!(
            FaceDirections::behind(Vec3::new(34., -8., 14.), min, max)
                .hides(octant)
        );
        for eye in [
            Vec3::new(32., -8., 14.),
            Vec3::new(34., 1., 14.),
            Vec3::splat(16.),
        ] {
            assert!(!FaceDirections::behind(eye, min, max).hides(octant));
        }
        for side in Face::ALL {
            let outside = Vec3::splat(16.) + side.normal().as_vec3() * 32.;
            assert!(
                FaceDirections::behind(outside, min, max)
                    .hides(side.opposite().into())
            );
            assert!(
                !FaceDirections::behind(outside, min, max).hides(side.into())
            );
        }
    }
}
