//! Texture array references used by baked faces.

use std::collections::HashMap;

/// Where a texture lives in the block texture array.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub struct TextureRef {
    /// First array layer of the texture.
    pub base_layer: u16,
    /// Animation frame count; 1 for still textures.
    pub frames: u8,
    /// Milliseconds per frame; 0 for still textures.
    pub frame_ms: u16,
}

/// Texture name to array location, produced when the array is built.
#[derive(Clone, Debug, Default)]
pub struct TextureTable(pub HashMap<String, TextureRef>);

impl TextureTable {
    /// Looks up a texture by its file stem.
    #[must_use]
    pub fn get(&self, name: &str) -> Option<TextureRef> {
        self.0.get(name).copied()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_lookup_by_name() {
        let r = TextureRef {
            base_layer: 2,
            frames: 1,
            frame_ms: 0,
        };
        let t = TextureTable([("stone".to_owned(), r)].into());
        assert_eq!(t.get("stone"), Some(r));
        assert_eq!(t.get("dirt"), None);
    }
}
