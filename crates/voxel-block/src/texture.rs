//! Texture array references used by baked faces.

use std::collections::HashMap;

use crate::ResourceLocation;

/// Where a texture lives in the block texture array. Animation timing is
/// per layer, in the texture array's animation table.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub struct TextureRef {
    /// First array layer of the texture.
    pub base_layer: u16,
}

impl TextureRef {
    /// Array layers addressable by the 12-bit layer field of a packed voxel vertex.
    pub const MAX_LAYERS: u32 = 4096;
    /// Packed UV precision in steps per texture repeat.
    pub const UV_SCALE: f32 = 256.;
    /// Highest representable UV after rounding to a packed step.
    pub const MAX_UV_STEP: u32 = (1 << 14) - 1;
}

/// Texture name to array location, produced when the array is built.
#[derive(Clone, Debug, Default)]
pub struct TextureTable(pub HashMap<ResourceLocation, TextureRef>);

impl TextureTable {
    /// Looks up a texture by its id.
    #[must_use]
    pub fn get(&self, id: &ResourceLocation) -> Option<TextureRef> {
        self.0.get(id).copied()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_lookup_by_name() {
        let r = TextureRef { base_layer: 2 };
        let id = |s: &str| s.parse::<ResourceLocation>().unwrap();
        let t = TextureTable([(id("block/stone"), r)].into());
        assert_eq!(t.get(&id("horizon:block/stone")), Some(r));
        assert_eq!(t.get(&id("block/dirt")), None);
    }
}
