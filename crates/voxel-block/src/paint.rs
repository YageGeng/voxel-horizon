//! Registry-wide palette of face paints, indexed by packed voxel vertices.

use std::collections::HashMap;

use crate::RegistryError;

/// Per-face color and lighting; RGB channels use the source texture's sRGB encoding.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct Paint {
    /// Color multiplier before conversion to linear light.
    pub tint: [u8; 3],
    /// Whether the surface participates in directional lighting.
    pub shade: bool,
    /// Local biome role shared with item forms; `tint` supplies the fallback.
    pub biome: Option<crate::BiomeTint>,
}

impl Default for Paint {
    /// Neutral paint leaves the source texture unchanged under normal lighting.
    fn default() -> Self {
        Self {
            tint: [255; 3],
            shade: true,
            biome: None,
        }
    }
}

impl Paint {
    /// Editable vertex color, with the shade flag in the fourth channel.
    #[must_use]
    pub fn vertex(self) -> [u8; 4] {
        let [r, g, b] = self.tint;
        [r, g, b, if self.shade { 255 } else { 0 }]
    }

    /// Packs the palette entry uploaded for shaders: RGB in bytes 0-2, the shade switch in
    /// bit 24 and the [`BiomeTint`](crate::BiomeTint) code in bits 25-27.
    /// The three-bit role identifies a palette column or turf, without storing a location.
    #[must_use]
    pub fn packed(self) -> u32 {
        let [r, g, b] = self.tint.map(u32::from);
        let biome = self.biome.map_or(0, |biome| biome as u32);
        r | g << 8 | b << 16 | u32::from(self.shade) << 24 | biome << 25
    }
}

/// Index of a face's [`Paint`](crate::Paint) in the registry palette; zero is the default paint.
///
/// Only [`PaintPalette::intern`](crate::PaintPalette::intern) creates indices, so every
/// index names exactly one palette entry.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub struct FacePaint(u16);

impl FacePaint {
    /// Position in [`BlockRegistry::paints`](crate::BlockRegistry::paints).
    #[must_use]
    pub fn index(self) -> u16 {
        self.0
    }
}

/// Distinct paints in first-seen order; a face stores only its [`FacePaint`] index.
#[derive(Debug)]
pub struct PaintPalette {
    paints: Vec<Paint>,
    index: HashMap<Paint, FacePaint>,
}

impl Default for PaintPalette {
    /// Reserves index zero for the default white, shaded paint.
    fn default() -> Self {
        Self {
            paints: vec![Paint::default()],
            index: HashMap::from([(Paint::default(), FacePaint::default())]),
        }
    }
}

impl PaintPalette {
    /// Entries addressable by the 12-bit palette field of a packed vertex.
    pub const MAX: usize = 4096;

    /// Returns the index of `paint`, adding it on first use.
    ///
    /// # Errors
    /// [`RegistryError::TooManyPaints`] once a new paint would exceed [`Self::MAX`].
    pub fn intern(&mut self, paint: Paint) -> Result<FacePaint, RegistryError> {
        if let Some(&index) = self.index.get(&paint) {
            return Ok(index);
        }
        let count = self.paints.len() + 1;
        let index = match u16::try_from(self.paints.len()) {
            Ok(index) if count <= Self::MAX => FacePaint(index),
            _ => return Err(RegistryError::TooManyPaints { count }),
        };
        self.paints.push(paint);
        self.index.insert(paint, index);
        Ok(index)
    }
}

impl From<PaintPalette> for Vec<Paint> {
    /// Hands the finished palette to the registry; entry `i` is the paint of index `i`.
    fn from(palette: PaintPalette) -> Self {
        palette.paints
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The default paint is index zero, and equal paints share one entry.
    #[test]
    fn paint_palette_deduplicates_and_reserves_default() {
        let mut p = PaintPalette::default();
        assert_eq!(p.intern(Paint::default()).unwrap(), FacePaint::default());
        let fence = Paint {
            tint: [224, 211, 190],
            shade: true,
            biome: None,
        };
        let index = p.intern(fence).unwrap();
        assert_eq!(index.index(), 1);
        assert_eq!(p.intern(fence).unwrap(), index);
        let flat = Paint {
            shade: false,
            ..fence
        };
        assert_eq!(p.intern(flat).unwrap().index(), 2);
        let grass = Paint {
            biome: Some(crate::BiomeTint::Water),
            ..fence
        };
        assert_eq!(p.intern(grass).unwrap().index(), 3);
        assert_eq!(grass.packed() >> 24, 1 | 3 << 1);
        assert_eq!(Vec::from(p), [Paint::default(), fence, flat, grass]);
    }

    /// The 4097th distinct paint cannot be addressed by a 12-bit index.
    #[test]
    fn paint_palette_overflow_is_an_error() {
        let mut p = PaintPalette::default();
        for i in 1..PaintPalette::MAX {
            let i = u32::try_from(i).unwrap();
            p.intern(Paint {
                tint: [(i & 255) as u8, (i >> 8) as u8, 7],
                shade: true,
                biome: None,
            })
            .unwrap();
        }
        let err = p
            .intern(Paint {
                tint: [0, 0, 9],
                shade: true,
                biome: None,
            })
            .unwrap_err();
        assert!(matches!(err, RegistryError::TooManyPaints { count: 4097 }));
        assert!(err.to_string().ends_with("4097 (limit 4096)"), "{err}");
    }

    /// GPU entries hold RGB in the low bytes and the shade switch in bit 24.
    #[test]
    fn packed_entry_layout() {
        let paint = Paint {
            tint: [1, 2, 3],
            shade: true,
            biome: None,
        };
        assert_eq!(paint.packed(), 0x0103_0201);
        // The soil marker is independent of the palette role shared with grass.
        let turf = Paint {
            biome: Some(crate::BiomeTint::Turf),
            ..paint
        };
        assert_eq!(turf.packed(), 0x0b03_0201);
    }
}
