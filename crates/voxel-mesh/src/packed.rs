//! The 128-bit packed voxel vertex, bit-for-bit the layout `voxel_packed.wesl` decodes.

use glam::{UVec3, Vec2, Vec3};
use typed_builder::TypedBuilder;
use voxel_block::{BiomeTint, FacePaint, PaintPalette, PlantVoxel, TextureRef};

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
// A tagged water vertex carries a current. On dry geometry the same bit
// selects either an item pigment or a terrain-neighborhood mask.
const EXTENDED: Field = Field {
    offset: 127,
    count: 1,
};

/// A streamed sheet uses integral X/Z corners. Tag its two unused 14-bit fractions
/// with the otherwise unused face code, leaving custom meshes and model UVs intact.
const CURRENT_FACE: u32 = 7;
const FRACTION: u32 = (1 << 14) - 1;

/// Shared current at a water vertex. Horizontal components steer the strip, and
/// the downward component rolls its lighting normal from a slope onto a wall.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct WaterCurrent {
    /// Horizontal motion in [-1, 1] and vertical motion in [-1, 0].
    pub velocity: Vec3,
    /// Whether the corner touches the foot of a falling column.
    pub impact: bool,
    /// The quiet surface layer to blend back to as the current dies away.
    pub still_layer: u16,
}

impl WaterCurrent {
    /// Quantize current strength into the two spare AO bits without taking a square root.
    pub(crate) fn strength(self) -> u16 {
        const FAST: f32 = 0.84;
        const MODERATE: f32 = 0.5;
        let speed = self.velocity.length_squared();
        if self.impact || speed > FAST * FAST {
            3
        } else if speed > MODERATE * MODERATE {
            2
        } else {
            u16::from(speed > 0.)
        }
    }

    /// Pack the original face, still layer, impact and three four-bit current
    /// components into the X/Z fractions decoded by `voxel_packed.wesl`.
    fn encode(self, face: u8) -> u32 {
        let [x, y, z] = self.velocity.to_array();
        // These codes are non-negative; biasing by half a step rounds
        // before the integer conversion without a per-component math call.
        let horizontal =
            |v: f32| ((v * 7. + 7.5) as i32).clamp(0, 14).cast_unsigned();
        let down = ((-y * 15. + 0.5) as i32).clamp(0, 15).cast_unsigned();
        u32::from(self.still_layer).min(LAYER.max())
            | u32::from(self.impact) << 12
            | u32::from(face) << 13
            | horizontal(x) << 16
            | horizontal(z) << 20
            | down << 24
    }

    /// Recover both the geometric face and its independently smoothed current.
    fn decode(data: u32) -> (u8, Self) {
        let horizontal = |shift: u32| (((data >> shift) & 15) as f32 - 7.) / 7.;
        let velocity = Vec3::new(
            horizontal(16),
            -((data >> 24) as f32) / 15.,
            horizontal(20),
        );
        (
            (data >> 13 & 7) as u8,
            Self {
                velocity,
                impact: data & (1 << 12) != 0,
                still_layer: (data & LAYER.max()) as u16,
            },
        )
    }
}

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
    /// Sky deficit and block light nibbles above two AO bits. Flowing water
    /// repurposes the latter for current strength at a landing (0 quiet, 3 full).
    #[builder(default)]
    pub light: u16,
    /// Registry paint palette index.
    #[builder(default)]
    pub paint: u16,
    /// Samples `layer` of the fluid texture array, vanilla flowing-water sprite.
    #[builder(default)]
    pub flowing: bool,
    /// Only a streamed flowing face can use its integral X/Z lanes for a current.
    #[builder(default)]
    pub current: Option<WaterCurrent>,
    /// Item volumes have no texture layer and store one linear RGBA voxel in its place.
    #[builder(default)]
    pub voxel: Option<PlantVoxel>,
    /// Eligible same-height neighbours of a gridded terrain face.
    #[builder(default)]
    pub neighbors: u8,
}

impl PackedVertex {
    /// Face code of tilted faces, whose normal the fragment stage derives from the triangle.
    pub const TILTED: u8 = 6;

    /// Positions are stored as `(p + 8) * 16384`, covering chunk-local `[-8, 56)`.
    const POSITION_ORIGIN: f32 = 8.0;
    const POSITION_SCALE: f32 = 16384.0;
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
        // Keep the grid used for bounds clean, even when the GPU words carry a current.
        let mut face = u32::from(self.face);
        if let Some(current) = self.current {
            if self.water
                && self.flowing
                && face < CURRENT_FACE
                && (position.x | position.z) & FRACTION == 0
            {
                let data = current.encode(self.face);
                bits |= u128::from(data & FRACTION) << X.offset
                    | u128::from(data >> 14) << Z.offset;
                clamped |= u32::from(current.still_layer) > LAYER.max();
                face = CURRENT_FACE;
            } else {
                // A non-grid mesh keeps its exact geometry and reports the unsupported field.
                clamped = true;
            }
        }
        let mut extended = self.water && self.flowing;
        if let Some(voxel) =
            self.voxel.filter(|_| self.item_light && !self.water)
        {
            // The 40-bit UV/layer region is free on constant-colour volume faces.
            bits |= u128::from(u32::from_le_bytes(voxel.rgba)) << U.offset
                | u128::from(voxel.tint.map_or(0, |role| role as u8))
                    << (U.offset + 32);
            extended = true;
        } else {
            for (field, uv) in [U, V].into_iter().zip(self.uv.to_array()) {
                clamped |= field.quantize(&mut bits, uv, Self::UV_SCALE);
            }
            clamped |= LAYER.put(&mut bits, u32::from(self.layer));
            // Only integral X coordinates can lend their fractional bits. The
            // unmodified grid above continues to define the actual mesh bounds.
            if self.neighbors != 0
                && !self.water
                && !self.item_light
                && position.x & FRACTION == 0
            {
                bits |= u128::from(self.neighbors);
                extended = true;
            }
        }
        for (field, value) in [
            (FACE, face),
            (WATER, u32::from(self.water)),
            (ITEM_LIGHT, u32::from(self.item_light)),
            (LIGHT, u32::from(self.light)),
            (PAINT, u32::from(self.paint)),
            (EXTENDED, u32::from(extended)),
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
        // A tagged sheet stores no horizontal sub-block displacement.
        let tagged = EXTENDED.get(bits) != 0;
        let mask =
            if FACE.get(bits) == CURRENT_FACE && tagged && WATER.get(bits) != 0
            {
                !FRACTION
            } else {
                u32::MAX
            };
        let seam = tagged && WATER.get(bits) == 0 && ITEM_LIGHT.get(bits) == 0;
        Self::grid_position(UVec3::new(
            X.get(bits) & if seam { !FRACTION } else { mask },
            Y.get(bits),
            Z.get(bits) & mask,
        ))
    }
}

impl From<[u32; 4]> for PackedVertex {
    /// Decodes the GPU words exactly as `voxel_packed.wesl` does.
    fn from(words: [u32; 4]) -> Self {
        let bits = bits(words);
        let uv =
            Vec2::new(U.get(bits) as f32, V.get(bits) as f32) / Self::UV_SCALE;
        let extended = EXTENDED.get(bits) == 1;
        let flowing = extended && WATER.get(bits) == 1;
        let item = ITEM_LIGHT.get(bits) == 1;
        let voxel = (extended && !flowing && item).then(|| PlantVoxel {
            rgba: ((bits >> U.offset) as u32).to_le_bytes(),
            tint: BiomeTint::try_from((bits >> (U.offset + 32)) as u8).ok(),
        });
        let neighbors = if extended && !flowing && !item {
            bits as u8
        } else {
            0
        };
        let mut face = FACE.get(bits) as u8;
        let current = (flowing && u32::from(face) == CURRENT_FACE).then(|| {
            let data = X.get(bits) & FRACTION | (Z.get(bits) & FRACTION) << 14;
            let (original, sample) = WaterCurrent::decode(data);
            face = original;
            sample
        });
        // Every field below is at most 12 bits wide.
        // A solid voxel has no authored UVs or layer.
        Self::builder()
            .position(Self::decode_position(words))
            .uv(if voxel.is_some() { Vec2::ZERO } else { uv })
            .layer(if voxel.is_some() {
                0
            } else {
                LAYER.get(bits) as u16
            })
            .face(face)
            .water(WATER.get(bits) == 1)
            .item_light(ITEM_LIGHT.get(bits) == 1)
            .light(LIGHT.get(bits) as u16)
            .paint(PAINT.get(bits) as u16)
            .flowing(flowing)
            .current(current)
            .voxel(voxel)
            .neighbors(neighbors)
            .build()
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

    /// All eight terrain directions and voxel pigments round-trip without
    /// perturbing a corner position, an item light or the paint index.
    #[test]
    fn extended_dry_vertices_preserve_masks_and_positions() {
        for neighbors in 1..=u8::MAX {
            let v = PackedVertex::builder()
                .position(Vec3::new(32., 3.75, 0.))
                .uv(Vec2::new(1., 0.5))
                .layer(4095)
                .light(1023)
                .paint(4095)
                .neighbors(neighbors)
                .build();
            assert_eq!(round_trip(v), v);
        }
        for (rgba, tint) in [
            ([254, 128, 3, 255], None),
            ([1, 20, 7, 121], Some(BiomeTint::Grass)),
        ] {
            let voxel = PlantVoxel { rgba, tint };
            let v = PackedVertex::builder()
                .position(Vec3::new(-0.25, 0.5, 0.125))
                .item_light(true)
                .voxel(Some(voxel))
                .face(4)
                .build();
            assert_eq!(round_trip(v), v);
        }
    }

    /// A current must not shift geometry, corrupt the face code, or consume
    /// light, tint or UV precision even at the negative chunk boundary.
    #[test]
    fn sheet_corners_preserve_model_fields_and_exact_bounds() {
        for face in 0..=PackedVertex::TILTED {
            let current = WaterCurrent {
                velocity: Vec3::new(-1., -0.6, 3. / 7.),
                impact: face % 2 == 0,
                still_layer: 4095,
            };
            let vertex = PackedVertex::builder()
                .position(Vec3::new(-1., 31.625, 32.))
                .uv(Vec2::new(2.25, 3.125))
                .layer(93)
                .water(true)
                .flowing(true)
                .paint(112)
                .light(0x1f3)
                .face(face)
                .current(Some(current))
                .build();
            assert_eq!(round_trip(vertex), vertex);
            let mut buffer = crate::MeshBuffers::default();
            buffer.push(vertex);
            assert_eq!(
                buffer.bounds(),
                Some((vertex.position, vertex.position))
            );
            assert_eq!(
                PackedVertex::decode_position(buffer.vertices()[0]),
                vertex.position
            );
        }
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

    /// A non-water face cannot consume the flow flag or overwrite its tile coordinates.
    #[test]
    fn solid_face_preserves_uvs_and_leaves_flow_clear() {
        let uv = Vec2::new(23., 17.5);
        let v = PackedVertex::builder().uv(uv).flowing(true).build();
        let (words, clamped) = v.encode();
        assert!(!clamped);
        assert_eq!(words[3] >> 31, 0);
        assert_eq!(PackedVertex::from(words).uv, uv);
    }
}
