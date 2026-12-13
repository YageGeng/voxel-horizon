//! The 128-bit packed voxel vertex, bit-for-bit the layout `voxel_packed.wesl` decodes.

use glam::{UVec3, Vec2, Vec3};
use typed_builder::TypedBuilder;
use voxel_block::{FacePaint, PaintPalette, TextureRef};

/// One field of the 128-bit vertex: first bit (bit 0 is the low bit of word 0) and width.
#[derive(Clone, Copy)]
struct Field {
    offset: u32,
    count: u32,
}

impl Field {
    /// Largest value the field can hold.
    const fn max(self) -> u32 {
        (1 << self.count) - 1
    }

    /// Stores `value` saturated to the field; returns whether it had to saturate.
    fn put(self, bits: &mut u128, value: u32) -> bool {
        *bits |= u128::from(value.min(self.max())) << self.offset;
        value > self.max()
    }

    /// Reads the field back.
    fn get(self, bits: u128) -> u32 {
        (bits >> self.offset) as u32 & self.max()
    }

    /// Stores `value * scale` rounded and saturated to the field; returns whether it had to saturate.
    fn quantize(self, bits: &mut u128, value: f32, scale: f32) -> bool {
        let q = (value * scale).round();
        // Float-to-int `as` saturates: negatives and NaN become zero, `put` caps the top.
        #[expect(
            clippy::cast_sign_loss,
            reason = "negative values saturate to zero and are reported below"
        )]
        let stored = q as u32;
        self.put(bits, stored) || q < 0.0 || q.is_nan()
    }
}

const X: Field = Field {
    offset: 0,
    count: 20,
};
const Y: Field = Field {
    offset: 20,
    count: 20,
};
const Z: Field = Field {
    offset: 40,
    count: 20,
};
const U: Field = Field {
    offset: 60,
    count: 14,
};
const V: Field = Field {
    offset: 74,
    count: 14,
};
const LAYER: Field = Field {
    offset: 88,
    count: 12,
};
const FACE: Field = Field {
    offset: 100,
    count: 3,
};
const WATER: Field = Field {
    offset: 103,
    count: 1,
};
const ITEM_LIGHT: Field = Field {
    offset: 104,
    count: 1,
};
const LIGHT: Field = Field {
    offset: 105,
    count: 10,
};
const PAINT: Field = Field {
    offset: 115,
    count: 12,
};
const FLOWING: Field = Field {
    offset: 127,
    count: 1,
};

// Content loading caps layers and paints at what these fields can address.
const _: () = assert!(U.max() == TextureRef::MAX_UV_STEP && V.max() == U.max());
const _: () = assert!(LAYER.max() + 1 == TextureRef::MAX_LAYERS);
const _: () = assert!(PAINT.max() as usize + 1 == PaintPalette::MAX);

/// The 128 bits of a vertex, word 0 lowest.
fn bits(words: [u32; 4]) -> u128 {
    words
        .iter()
        .rev()
        .fold(0, |acc, &w| acc << 32 | u128::from(w))
}

/// One vertex in decoded form; [`PackedVertex::encode`] and `From<[u32; 4]>` convert to and
/// from the 16-byte GPU representation.
#[derive(Clone, Copy, Debug, Default, PartialEq, TypedBuilder)]
pub struct PackedVertex {
    /// Chunk-local position, kept to 1/16384 of a block inside `[-8, 56)`.
    #[builder(default)]
    pub position: Vec3,
    /// Texture coordinates inside one array layer, kept to 1/256 inside `[0, 64)`.
    #[builder(default)]
    pub uv: Vec2,
    /// Base texture array layer.
    #[builder(default)]
    pub layer: u16,
    /// Face code from [`PackedVertex::face_code`].
    #[builder(default)]
    pub face: u8,
    /// Water surface, shaded by the blended pipeline's back faces.
    #[builder(default)]
    pub water: bool,
    /// Item model whose light comes from the per-instance mesh tag instead of [`Self::light`].
    #[builder(default)]
    pub item_light: bool,
    /// Light word: sky deficit and block light nibbles above two AO bits.
    #[builder(default)]
    pub light: u16,
    /// Registry paint palette index.
    #[builder(default)]
    pub paint: u16,
    /// Samples `layer` of the fluid texture array, vanilla flowing-water sprite.
    #[builder(default)]
    pub flowing: bool,
    /// Source pigments replace the cube UVs only on non-water terrain.
    #[builder(default, setter(strip_option))]
    pub pigment: Option<[u8; 3]>,
}

impl PackedVertex {
    /// Face code of tilted faces, whose normal the fragment stage derives from the triangle.
    pub const TILTED: u8 = 6;

    /// Positions are stored as `(p + 8) * 16384`, covering chunk-local `[-8, 56)`.
    const POSITION_ORIGIN: f32 = 8.0;
    const POSITION_SCALE: f32 = 16384.0;
    /// Replace only the UV and mode bits once a greedy rectangle's material is known.
    pub(crate) fn set_pigment(words: &mut [u32; 4], [r, g, b]: [u8; 3]) {
        let color = u32::from_le_bytes([r, g, b, 0]);
        let [_, y, z, w] = words;
        *y = (*y & 0x0fff_ffff) | (color << 28);
        *z = (*z & 0xff00_0000) | (color >> 4);
        *w |= 1 << 31;
    }

    /// UVs are stored as `uv * 256`, covering `[0, 64)` texture repeats.
    const UV_SCALE: f32 = TextureRef::UV_SCALE;

    /// Face code of a normal: 0-5 for +X, -X, +Y, -Y, +Z, -Z, and [`Self::TILTED`] otherwise.
    #[must_use]
    pub fn face_code(normal: Vec3) -> u8 {
        (0u8..3)
            .zip(normal.to_array())
            .find(|(_, v)| v.abs() >= 1.0 - 1e-4)
            .map_or(Self::TILTED, |(axis, v)| axis * 2 + u8::from(v < 0.0))
    }

    /// Decodes the axis normal. Zero tells the shader to derive a tilted normal from geometry.
    #[must_use]
    pub fn normal(&self) -> Vec3 {
        match self.face {
            0 => Vec3::X,
            1 => Vec3::NEG_X,
            2 => Vec3::Y,
            3 => Vec3::NEG_Y,
            4 => Vec3::Z,
            5 => Vec3::NEG_Z,
            _ => Vec3::ZERO,
        }
    }

    /// Reconstructs the shader's second UV light channel, including water and per-instance items.
    #[must_use]
    #[expect(
        clippy::indexing_slicing,
        reason = "the two AO bits index exactly four levels"
    )]
    pub fn signed_light(&self) -> f32 {
        if self.item_light {
            return 0.;
        }
        let ao = crate::MeshBuffers::AO_BRIGHTNESS[usize::from(self.light & 3)];
        let light = 2. * f32::from(self.light >> 2) + ao;
        if self.water { -light } else { light }
    }

    /// Shared fields of every corner of one face; callers fill in position, UV and light.
    pub(crate) fn surface(
        normal: Vec3,
        layer: u16,
        paint: FacePaint,
        water: bool,
    ) -> Self {
        Self::builder()
            .layer(layer)
            .face(Self::face_code(normal))
            .water(water)
            .paint(paint.index())
            .build()
    }

    /// The four GPU words, and whether any field had to saturate.
    #[must_use]
    pub fn encode(&self) -> ([u32; 4], bool) {
        let (words, clamped, _) = self.encode_with_position();
        (words, clamped)
    }

    /// Returns the stored grid position alongside the words so bounds need no decoding pass.
    pub(crate) fn encode_with_position(&self) -> ([u32; 4], bool, UVec3) {
        let grid = ((self.position + Self::POSITION_ORIGIN)
            * Self::POSITION_SCALE)
            .round();
        let position = grid.as_uvec3().min(UVec3::splat(X.max()));
        let mut clamped = position.as_vec3() != grid;
        let mut bits = u128::from(position.x) << X.offset
            | u128::from(position.y) << Y.offset
            | u128::from(position.z) << Z.offset;
        let pigment = self.pigment.filter(|_| !self.water && !self.item_light);
        if let Some([r, g, b]) = pigment {
            bits |= u128::from(u32::from_le_bytes([r, g, b, 0])) << U.offset;
        } else {
            for (field, uv) in [U, V].into_iter().zip(self.uv.to_array()) {
                clamped |= field.quantize(&mut bits, uv, Self::UV_SCALE);
            }
        }
        for (field, value) in [
            (LAYER, u32::from(self.layer)),
            (FACE, u32::from(self.face)),
            (WATER, u32::from(self.water)),
            (ITEM_LIGHT, u32::from(self.item_light)),
            (LIGHT, u32::from(self.light)),
            (PAINT, u32::from(self.paint)),
            (
                FLOWING,
                u32::from(self.water && self.flowing || pigment.is_some()),
            ),
        ] {
            clamped |= field.put(&mut bits, value);
        }
        // Truncation splits the 128 bits into little-endian words.
        let words = [0, 32, 64, 96].map(|shift| (bits >> shift) as u32);
        (words, clamped, position)
    }

    /// Applies the same grid transform as the vertex shader, once per bound.
    pub(crate) fn grid_position(position: UVec3) -> Vec3 {
        position.as_vec3() / Self::POSITION_SCALE - Self::POSITION_ORIGIN
    }

    /// Only the position of packed `words`, for callers that need no other field.
    #[must_use]
    pub fn decode_position(words: [u32; 4]) -> Vec3 {
        let bits = bits(words);
        Self::grid_position(UVec3::new(X.get(bits), Y.get(bits), Z.get(bits)))
    }
}

impl From<[u32; 4]> for PackedVertex {
    /// Decodes the GPU words exactly as `voxel_packed.wesl` does.
    fn from(words: [u32; 4]) -> Self {
        let bits = bits(words);
        let uv =
            Vec2::new(U.get(bits) as f32, V.get(bits) as f32) / Self::UV_SCALE;
        // Every field below is at most 12 bits wide.
        let special = FLOWING.get(bits) == 1;
        let water = WATER.get(bits) == 1;
        let mut vertex = Self::builder()
            .position(Self::decode_position(words))
            .uv(uv)
            .layer(LAYER.get(bits) as u16)
            .face(FACE.get(bits) as u8)
            .water(WATER.get(bits) == 1)
            .item_light(ITEM_LIGHT.get(bits) == 1)
            .light(LIGHT.get(bits) as u16)
            .paint(PAINT.get(bits) as u16)
            .flowing(special && water)
            .build();
        if special && !water && !vertex.item_light {
            let [r, g, b, _] = ((bits >> U.offset) as u32).to_le_bytes();
            vertex.pigment = Some([r, g, b]);
            // Match the planar projection in voxel_packed.wesl for editable meshes.
            let n = vertex.normal().abs();
            let p = vertex.position;
            vertex.uv = Vec2::new(
                if n.x > 0.5 { p.z } else { p.x },
                if n.y > 0.5 { p.z } else { -p.y },
            ) + Vec2::new(8., 40.);
        }
        vertex
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Editors expose the same face, light and medium signals as the packed vertex shader.
    #[test]
    fn editable_channels_follow_packed_semantics() {
        for normal in [
            Vec3::X,
            Vec3::NEG_X,
            Vec3::Y,
            Vec3::NEG_Y,
            Vec3::Z,
            Vec3::NEG_Z,
        ] {
            let face = PackedVertex::face_code(normal);
            assert_eq!(
                PackedVertex::builder().face(face).build().normal(),
                normal
            );
        }
        for (ao, brightness) in [0.45, 0.6, 0.8, 1.].into_iter().enumerate() {
            let mut vertex =
                PackedVertex::builder().light((37 << 2) | ao as u16).build();
            assert_eq!(vertex.signed_light(), 74. + brightness);
            vertex.water = true;
            assert_eq!(vertex.signed_light(), -(74. + brightness));
            vertex.item_light = true;
            assert_eq!(vertex.signed_light(), 0.);
        }
    }

    /// Encodes and decodes one vertex.
    fn round_trip(vertex: PackedVertex) -> PackedVertex {
        let (words, clamped) = vertex.encode();
        assert!(!clamped);
        PackedVertex::from(words)
    }

    /// Grid and 1/16 positions are exact; every other field keeps its full range.
    #[test]
    fn packed_vertex_round_trips() {
        for position in [[0., 0., 0.], [32., 32., 32.], [-1., 33.0625, 12.4375]]
        {
            let v = PackedVertex::builder()
                .position(Vec3::from_array(position))
                .build();
            assert_eq!(round_trip(v), v);
        }
        let v = PackedVertex::builder()
            .position(Vec3::ONE)
            .uv(Vec2::new(31.5, 0.25))
            .layer(4095)
            .face(PackedVertex::TILTED)
            .water(true)
            .item_light(true)
            .light(0x3FF)
            .paint(4095)
            .flowing(true)
            .build();
        assert_eq!(round_trip(v), v);
    }

    /// Fields straddling 32-bit words keep their extremes without leaking into neighbours.
    #[test]
    fn fields_crossing_word_boundaries() {
        let top = (1_048_575. / 16384.) - 8.;
        let uv_top = 16_383. / 256.;
        let v = PackedVertex::builder()
            .position(Vec3::new(-8., top, -8.))
            .uv(Vec2::new(uv_top, 0.))
            .layer(4095)
            .build();
        assert_eq!(round_trip(v), v);
        let v = PackedVertex::builder().position(Vec3::splat(-8.)).build();
        assert_eq!(round_trip(v), v);
    }

    /// The spec's bit offsets: x at bit 0, light at 105 and paint at 115 (the high word).
    #[test]
    fn fields_land_on_the_spec_bits() {
        let (words, _) = PackedVertex::builder()
            .position(Vec3::new(-8. + 1. / 16384., -8., -8.))
            .light(1)
            .paint(1)
            .build()
            .encode();
        assert_eq!(words, [1, 0, 0, (1 << 9) | (1 << 19)]);
    }

    /// The six axes map to codes 0-5; anything tilted asks the fragment stage for a normal.
    #[test]
    fn axial_normals_and_tilted_faces() {
        let axes = [Vec3::X, -Vec3::X, Vec3::Y, -Vec3::Y, Vec3::Z, -Vec3::Z];
        for (code, normal) in (0u8..).zip(axes) {
            assert_eq!(PackedVertex::face_code(normal), code);
        }
        let tilted = Vec3::new(1., 1., 0.).normalize();
        assert_eq!(PackedVertex::face_code(tilted), PackedVertex::TILTED);
    }

    /// Integer fields wider than their bits saturate instead of wrapping, and are reported.
    #[test]
    fn oversized_integer_fields_saturate_and_are_reported() {
        for vertex in [
            PackedVertex::builder().light(0x400).build(),
            PackedVertex::builder().face(9).build(),
            PackedVertex::builder().paint(4096).build(),
        ] {
            let (words, clamped) = vertex.encode();
            assert!(clamped, "{vertex:?}");
            let v = PackedVertex::from(words);
            assert_eq!(
                (v.light, v.face, v.paint),
                (
                    vertex.light.min(0x3FF),
                    vertex.face.min(7),
                    vertex.paint.min(4095)
                )
            );
        }
    }

    /// Values outside the representable ranges saturate at the nearest bound and are reported.
    #[test]
    fn out_of_range_values_clamp() {
        let (words, clamped) = PackedVertex::builder()
            .position(Vec3::new(-9., 60., 0.))
            .uv(Vec2::new(70., -1.))
            .layer(5000)
            .build()
            .encode();
        assert!(clamped);
        let v = PackedVertex::from(words);
        assert_eq!(v.position.x, -8.);
        assert_eq!(v.position.y, (1_048_575. / 16384.) - 8.);
        assert_eq!(v.uv, Vec2::new(16_383. / 256., 0.));
        assert_eq!(v.layer, 4095);
    }

    /// A painted side retains RGB and projected UVs without impersonating a flowing fluid.
    #[test]
    fn pigment_and_flowing_have_disjoint_modes() {
        let v = PackedVertex::builder()
            .position(Vec3::new(3., 5., 7.))
            .face(0)
            .pigment([11, 77, 190])
            .build();
        let (words, clamped) = v.encode();
        let decoded = PackedVertex::from(words);
        assert!(!clamped && !decoded.flowing);
        assert_eq!(decoded.pigment, v.pigment);
        assert_eq!(decoded.uv, Vec2::new(15., 35.));
        assert_eq!(decoded.encode().0, words);
    }
}
