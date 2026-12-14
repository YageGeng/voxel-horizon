//! Rasterize a continuous tree into the portion of one chunk above its actual terrain.
use super::Tree;
use crate::regional::{column::Column, field::hash, palette::Palette};
use glam::{I64Vec2, IVec3, Vec3};
use voxel_block::BlockId;
use voxel_chunk::Chunk;

impl Tree {
    /// Evaluate tapered wood and ellipsoidal leaves separately. Their closest
    /// points differ on a sloping twig when the leaf envelope is vertically compressed.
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
            let hi = high.min(IVec3::splat(Self::LAST) - root);
            if lo.cmpgt(hi).any() {
                continue;
            }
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
            for z in lo.z..=hi.z {
                for x in lo.x..=hi.x {
                    let col =
                        (x + root.x + (z + root.z) * Chunk::SIZE) as usize;
                    let terrain = columns[col].surface.terrain;
                    let floor =
                        terrain.water.map_or(terrain.ground, |(_, y)| y);
                    // Even buttress roots stay above rock, water and caves.
                    // Clip only the write coordinates. All distances remain tree-relative.
                    for y in lo.y.max(floor + 1 - self.ground)..=hi.y {
                        let index = col
                            + ((root.y + y) * Chunk::SIZE * Chunk::SIZE)
                                as usize;
                        let delta = Vec3::new(x as f32, y as f32, z as f32)
                            - branch.start;
                        let t = (delta.dot(axis) * inv_length)
                            .clamp(0., branch.woody);
                        let radius = branch.radii.x
                            + t * (branch.radii.y - branch.radii.x);
                        let at = cells[index];
                        // Zero-radius axes carry only palm blades, even if a
                        // voxel center happens to lie exactly on their axis.
                        if radius > 0.
                            && (delta - t * axis).length_squared()
                                <= radius * radius
                        {
                            // No scatter can obstruct a trunk. At arbitrary intersections
                            // wood wins over leaves, and the first trunk wins over later ones.
                            if at == BlockId::AIR
                                || (at != material.log
                                    && ids.logs.binary_search(&at).is_err())
                            {
                                cells[index] = material.log;
                            }
                        } else if at == BlockId::AIR && leafy {
                            let leaf = delta * scale;
                            let t = (leaf.dot(sprig) * inv_sprig).clamp(0., 1.);
                            let rel = leaf - t * sprig;
                            let d = rel.length_squared();
                            if d <= super::Branch::LEAF_DISTANCE_SQUARED
                                && self.covered(IVec3::new(x, y, z), d)
                            {
                                cells[index] =
                                    if self.snowy && rel.y > snow_line {
                                        material.frost
                                    } else {
                                        material.leaves
                                    };
                            }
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
