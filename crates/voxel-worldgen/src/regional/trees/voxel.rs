//! Rasterize a continuous tree into the portion of one chunk above its actual terrain.
use super::{Branch, Tree};
use crate::regional::{column::Column, field::hash, palette::Palette};
use glam::{I64Vec2, IVec2, IVec3, Vec3, Vec3Swizzles};
use typed_builder::TypedBuilder;
use voxel_block::BlockId;
use voxel_chunk::Chunk;

/// The vertical offset inside a leaf envelope also selects its frosted face.
pub(super) enum Part {
    Wood,
    Leaf(f32),
}

/// Axes and inverse lengths shared by every voxel tested against this branch.
#[derive(TypedBuilder)]
struct Projection<'a> {
    tree: &'a Tree,
    branch: Branch,
    axis: Vec3,
    inv_length: f32,
    scale: Vec3,
    sprig: Vec3,
    inv_sprig: f32,
}

impl Projection<'_> {
    /// Wood may replace other foliage. Leaves can only occupy empty cells.
    #[inline]
    fn sample(&self, point: IVec3, occupant: BlockId) -> Option<Part> {
        let branch = self.branch;
        let delta = point.as_vec3() - branch.start;
        let t =
            (delta.dot(self.axis) * self.inv_length).clamp(0., branch.woody);
        let radius = branch.radii.x + t * (branch.radii.y - branch.radii.x);
        // Zero-radius axes carry only palm blades.
        if radius > 0.
            && (delta - t * self.axis).length_squared() <= radius * radius
        {
            return Some(Part::Wood);
        }
        if occupant != BlockId::AIR || branch.leaf.x <= 0. {
            return None;
        }
        let leaf = delta * self.scale;
        let t = (leaf.dot(self.sprig) * self.inv_sprig).clamp(0., 1.);
        let rel = leaf - t * self.sprig;
        let d = rel.length_squared();
        (d <= Branch::LEAF_DISTANCE_SQUARED && self.tree.covered(point, d))
            .then_some(Part::Leaf(rel.y))
    }
}

impl Tree {
    /// Prepare the same tapered axis and stretched leaf envelope for both the
    /// dense rasterizer and sparse underside probes. Their closest points differ.
    fn project(&self, branch: Branch) -> Projection<'_> {
        let axis = branch.end - branch.start;
        let inv_length = axis.length_squared().max(0.0001).recip();
        let leafy = branch.leaf.x > 0.;
        let scale = if leafy {
            Vec3::new(branch.leaf.x, branch.leaf.y, branch.leaf.x).recip()
        } else {
            Vec3::ZERO
        };
        let sprig = axis * scale;
        let inv_sprig = sprig.length_squared().max(0.0001).recip();
        Projection::builder()
            .tree(self)
            .branch(branch)
            .axis(axis)
            .inv_length(inv_length)
            .scale(scale)
            .sprig(sprig)
            .inv_sprig(inv_sprig)
            .build()
    }

    /// Find the lowest real voxel in a selected column before slicing vertically.
    /// A conservative branch box alone can miss a hole at the ragged leaf edge.
    pub(super) fn underside(&self, point: IVec2) -> Option<(i32, Part)> {
        let p = point - self.root;
        let mut limit = self.bounds.1;
        let mut holder = None;
        for &branch in &self.branches {
            let (low, high) = branch.bounds();
            if low.y > limit
                || p.cmplt(low.xz()).any()
                || p.cmpgt(high.xz()).any()
            {
                continue;
            }
            let projection = self.project(branch);
            for y in low.y..=high.y.min(limit) {
                if let Some(part) =
                    projection.sample(IVec3::new(p.x, y, p.y), BlockId::AIR)
                {
                    // Keep checking this height until wood wins, as in draw().
                    limit = y - i32::from(matches!(part, Part::Wood));
                    holder = Some((self.ground + y, part));
                    break;
                }
            }
        }
        holder
    }

    /// Clip only the write coordinates. All distances remain tree-relative.
    #[expect(
        clippy::indexing_slicing,
        clippy::cast_sign_loss,
        reason = "The intersection lies inside the current chunk."
    )]
    pub(in super::super) fn draw(
        &self,
        bottom: i32,
        ids: &Palette,
        columns: &[Column],
        cells: &mut [BlockId],
    ) {
        if bottom > self.top()
            || bottom + Self::LAST < self.ground + self.bounds.0
        {
            return;
        }
        let root = IVec3::new(self.root.x, self.ground - bottom, self.root.y);
        let material = ids[self.species];
        let snow_line = if self.species == super::Species::Frostpine {
            0.12
        } else {
            0.48
        };
        for &branch in self.branches.iter() {
            let (low, high) = branch.bounds();
            let lo = low.max(-root);
            // A half-open box avoids a separate inclusive-end case in the
            // hot voxel loop. All bounds are small tree-relative integers.
            let end = (high + IVec3::ONE).min(IVec3::splat(Chunk::SIZE) - root);
            if lo.cmpge(end).any() {
                continue;
            }
            // Share the exact leaf edge with the canopy support search.
            let projection = self.project(branch);
            for z in lo.z..end.z {
                for x in lo.x..end.x {
                    let col =
                        (x + root.x + (z + root.z) * Chunk::SIZE) as usize;
                    let terrain = columns[col].surface.terrain;
                    let floor = terrain.top();
                    // Even buttress roots stay above rock, water and caves.
                    for y in lo.y.max(floor + 1 - self.ground)..end.y {
                        let index = col
                            + ((root.y + y) * Chunk::SIZE * Chunk::SIZE)
                                as usize;
                        let at = cells[index];
                        // Wood wins over leaves and scatter, the first trunk wins over later ones.
                        match projection.sample(IVec3::new(x, y, z), at) {
                            Some(Part::Wood)
                                if at == BlockId::AIR
                                    || (at != material.log
                                        && ids
                                            .logs
                                            .binary_search(&at)
                                            .is_err()) =>
                            {
                                cells[index] = material.log;
                            },
                            Some(Part::Leaf(up)) => {
                                cells[index] = if self.snowy && up > snow_line {
                                    material.frost
                                } else {
                                    material.leaves
                                };
                            },
                            _ => {},
                        }
                    }
                }
            }
        }
    }

    /// Keep connected interiors. Only perturb the thin mantle, using one value
    /// at a voxel even where multiple terminal leaf envelopes overlap.
    fn covered(&self, p: IVec3, distance: f32) -> bool {
        if distance < 0.69 {
            return true;
        }
        let bits =
            hash(p.y, I64Vec2::new(i64::from(p.x), i64::from(p.z)), self.seed);
        distance < 0.69 + (bits >> 56) as f32 * (0.55 / 255.)
    }
}
