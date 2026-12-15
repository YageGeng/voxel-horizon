// Decodes the 16-byte packed voxel vertex shared by the forward and prepass vertex entries.
// The 128-bit layout must match `PackedVertex` in crates/voxel-mesh/src/packed.rs:
// x 0..20, y 20..40, z 40..60, u 60..74, v 74..88, layer 88..100, face 100..103,
// water 103, item light 104, light + AO 105..115, paint 115..127, extended data 127.

import bevy_render::color_operations::srgb_to_linear;

// Flowing corners reuse the extreme AO codes to interpolate current strength.
const AO_MIN: f32 = 0.45;
const AO_MAX: f32 = 1.0;

// Packed `Paint` entries: sRGB RGB in bytes 0-2, the shade switch in bit 24 and the
// `BiomeTint` code (zero for none) in bits 25-27.
@group(constants::MATERIAL_BIND_GROUP) @binding(104)
var<storage, read> paints: array<u32>;

// Streamed meshes use one attribute. Editable meshes retain their public Bevy attributes.
struct VoxelInput {
    @builtin(instance_index) instance_index: u32,
    @if(!EDITABLE_VOXEL)
    @location(0) packed: vec4<u32>,
    @if(EDITABLE_VOXEL)
    @location(0) position: vec3<f32>,
    @if(EDITABLE_VOXEL)
    @location(1) normal: vec3<f32>,
    @if(EDITABLE_VOXEL)
    @location(2) uv: vec2<f32>,
    @if(EDITABLE_VOXEL)
    @location(3) uv_b: vec2<f32>,
    @if(EDITABLE_PAINT)
    @location(4) color: vec4<f32>,
}

// Fields in the shape Bevy's standard vertex outputs expect.
struct Unpacked {
    position: vec3<f32>,
    normal: vec3<f32>,
    uv: vec2<f32>,
    uv_b: vec2<f32>,
    color: vec4<f32>,
    // `BiomeTint` code of the paint; zero keeps `color`.
    biome: u32,
    // Velocity and landing mask. A positive layer identifies a streamed current.
    current: vec4<f32>,
    still_layer: u32,
}

// Reads `count` bits starting at bit `offset` of the 128-bit stream; fields may straddle two words.
fn bits(w: vec4<u32>, offset: u32, count: u32) -> u32 {
    let word = offset / 32u;
    let shift = offset % 32u;
    var value = w[word] >> shift;
    if shift + count > 32u {
        value |= w[word + 1u] << (32u - shift);
    }
    return value & ((1u << count) - 1u);
}

// Axis normal for face codes 0-5 (+X, -X, +Y, -Y, +Z, -Z); tilted faces (6) get zero and are derived per fragment.
fn face_normal(code: u32) -> vec3<f32> {
    var normal = vec3<f32>(0.0);
    if code < 6u {
        normal[code / 2u] = select(1.0, -1.0, (code & 1u) == 1u);
    }
    return normal;
}

// Mark the side (2) and bottom (3) before a hand or dropped stack rotates the cube.
// Top faces keep their ordinary shade flag. No extra vertex attribute is required.
fn face_mode(shade: f32, turf: bool, normal_y: f32) -> f32 {
    return select(shade, select(2.0, 3.0, normal_y < -0.5), turf && normal_y < 0.5);
}

// Restores position, normal, UVs, signed light and paint exactly as the mesher encoded them.
fn unpack(vertex: VoxelInput) -> Unpacked {
    @if(EDITABLE_VOXEL) {
        var color = vec4<f32>(1.0);
        var biome = 0u;
        @if(EDITABLE_PAINT) {
            // Codes 0 and 255 retain the ordinary unpainted shade switch.
            // Other codes store the biome role and shade bit from IntoEditableMesh.
            let mode = u32(round(vertex.color.a * 255.0));
            let kind = select(mode >> 1u, 0u, mode == 255u);
            biome = kind;
            let shade = f32(mode & 1u);
            color = vec4<f32>(srgb_to_linear(vertex.color.rgb), face_mode(shade, kind == 5u, vertex.normal.y));
        }
        // Editable meshes keep their original geometry and authored UV convention.
        return Unpacked(vertex.position, vertex.normal, vertex.uv, vertex.uv_b, color, biome, vec4(0.0), 0u);
    }
    @else {
        return decode_words(vertex.packed);
    }
}

// Extracts the integer fields of a streamed vertex.
fn decode_words(w: vec4<u32>) -> Unpacked {
    var out: Unpacked;
    out.position = vec3<f32>(
        f32(bits(w, 0u, 20u)),
        f32(bits(w, 20u, 20u)),
        f32(bits(w, 40u, 20u)),
    ) / 16384.0 - 8.0;
    out.uv = vec2<f32>(f32(bits(w, 60u, 14u)), f32(bits(w, 74u, 14u))) / 256.0;
    var face = bits(w, 100u, 3u);
    let extended = bits(w, 127u, 1u) != 0u;
    let water = bits(w, 103u, 1u) != 0u;
    let item = bits(w, 104u, 1u) != 0u;
    // A rigid plant face needs no UVs. These bytes are the same linear
    // pigment and tissue mask as in the highest-detail world atlas row.
    if extended && !water && item {
        let rgb = vec3(bits(w, 60u, 8u), bits(w, 68u, 8u), bits(w, 76u, 8u));
        out.normal = face_normal(face);
        out.uv = vec2(0.0);
        out.uv_b = vec2(0.0);
        out.color = vec4(vec3<f32>(rgb) / 255.0, 1.0);
        out.biome = 0x10000u | (bits(w, 84u, 8u) << 8u) | bits(w, 92u, 3u);
        return out;
    }
    var neighbors = 0u;
    if extended && !water {
        // Terrain uses only integral X corners here. Restore the exact
        // position in every pass, including shadows and motion vectors.
        neighbors = bits(w, 0u, 8u);
        out.position.x = floor(out.position.x);
    }
    // Face 7 tags integral water corners. The two 14-bit X/Z fractions hold
    // the still layer, impact flag, actual face, horizontal velocity and pitch.
    if face == 7u && extended && water {
        let data = bits(w, 0u, 14u) | (bits(w, 40u, 14u) << 14u);
        out.position.x = floor(out.position.x);
        out.position.z = floor(out.position.z);
        face = (data >> 13u) & 7u;
        let xz = (vec2<f32>(vec2(data >> 16u, data >> 20u) & vec2(15u)) - 7.0) / 7.0;
        out.current = vec4(xz.x, -f32(data >> 24u) / 15.0, xz.y, f32((data >> 12u) & 1u));
        out.still_layer = (data & 4095u) + 1u;
    }
    out.normal = face_normal(face);

    // |uv_b.y| = 2 * light levels + AO brightness; the sign marks water and zero selects per-instance light.
    var ao_brightness = array<f32, 4>(AO_MIN, 0.6, 0.8, AO_MAX);
    let level = bits(w, 105u, 10u);
    var light = 2.0 * f32(level >> 2u) + ao_brightness[level & 3u];
    if water {
        light = -light;
    }
    if item {
        light = 0.0;
    }
    // A negative layer, -(layer + 1), selects the fluid texture array for flowing water.
    let layer = f32(bits(w, 88u, 12u));
    let flowing = extended && light < 0.0;
    out.uv_b = vec2<f32>(select(layer, -layer - 1.0, flowing), light);
    // All faces retain authored UVs. Only the material role selects biome shading.
    let paint = paints[min(bits(w, 115u, 12u), arrayLength(&paints) - 1u)];
    let mode = face_mode(f32((paint >> 24u) & 1u), (paint & (1u << 27u)) != 0u, out.normal.y);
    // Linearize fixed paint once per vertex, retaining the same turf edge as terrain.
    out.color = vec4<f32>(
        srgb_to_linear(vec3<f32>(f32(paint & 0xFFu), f32((paint >> 8u) & 0xFFu), f32((paint >> 16u) & 0xFFu)) / 255.0),
        mode,
    );
    out.biome = ((paint >> 25u) & 7u) | (neighbors << 8u);
    return out;
}
