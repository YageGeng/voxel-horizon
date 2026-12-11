//! CPU opacity masks used during item model baking.

use bevy::math::{IVec3, UVec2, Vec2};
use voxel_block::BlockState;

#[cfg(feature = "client")]
use crate::TextureArray;

/// Which base-level texels of every layer are at least half opaque, kept on the CPU for
/// effects that pick single texels after the array's pixels move to the GPU.
#[derive(Clone, Debug, Default)]
pub struct OpaqueTexels {
    /// Texels per layer edge; zero until content loads.
    edge: u32,
    /// One bit per texel, layer by layer in row-major order.
    bits: Vec<u64>,
}

#[cfg(feature = "client")]
impl From<&TextureArray> for OpaqueTexels {
    /// Reads every layer's base level while the array still holds its pixels.
    fn from(array: &TextureArray) -> Self {
        let edge = array.image.width();
        let per_layer = (edge * edge) as usize;
        let layers = array.image.texture_descriptor.size.depth_or_array_layers;
        let mut bits = vec![0; (per_layer * layers as usize).div_ceil(64)];
        for layer in (0..layers).filter_map(|layer| u16::try_from(layer).ok()) {
            let Some(texels) = array.base_texels(layer) else {
                continue;
            };
            let start = usize::from(layer) * per_layer;
            for (i, [.., alpha]) in texels.iter().enumerate() {
                let bit = start + i;
                if *alpha >= 128
                    && let Some(word) = bits.get_mut(bit / 64)
                {
                    *word |= 1 << (bit % 64);
                }
            }
        }
        Self { edge, bits }
    }
}

impl OpaqueTexels {
    /// Texels per layer edge; zero until content loads.
    #[must_use]
    pub fn edge(&self) -> u32 {
        self.edge
    }

    /// Cells of an `edge`×`edge` grid over face parameters, numbered row by row from the
    /// bottom-left corner, whose center shows an opaque texel on at least one of `state`'s faces.
    #[must_use]
    pub fn covering(&self, state: &BlockState) -> Vec<u16> {
        let mut faces = Vec::new();
        state.for_each_face_group(IVec3::ZERO, |group| faces.extend(group));
        let edge = self.edge;
        (0..edge * edge)
            .filter(|&cell| {
                let p = (UVec2::new(cell % edge, cell / edge).as_vec2() + 0.5)
                    / edge as f32;
                faces.iter().any(|face| {
                    self.contains(face.texture.base_layer, face.uv_at(p))
                })
            })
            .filter_map(|cell| u16::try_from(cell).ok())
            .collect()
    }

    /// Whether `layer`'s texel under `uv` is opaque; coordinates wrap like the array's sampler.
    fn contains(&self, layer: u16, uv: Vec2) -> bool {
        let texel = (uv.rem_euclid(Vec2::ONE) * self.edge as f32)
            .as_uvec2()
            .min(UVec2::splat(self.edge.saturating_sub(1)));
        self.texel(layer, texel)
    }

    /// Whether `layer`'s texel at `texel` (from the top-left corner) is opaque; texels outside
    /// the layer are not.
    #[must_use]
    pub fn texel(&self, layer: u16, texel: UVec2) -> bool {
        let edge = self.edge as usize;
        if texel.x >= self.edge || texel.y >= self.edge {
            return false;
        }
        let bit = usize::from(layer) * edge * edge
            + texel.y as usize * edge
            + texel.x as usize;
        self.bits
            .get(bit / 64)
            .is_some_and(|word| word >> (bit % 64) & 1 == 1)
    }
}
