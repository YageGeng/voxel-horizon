// Decodes the 16-byte packed voxel vertex shared by the forward and prepass vertex entries.
// The 128-bit layout must match `PackedVertex` in crates/voxel-mesh/src/packed.rs:
// x 0..20, y 20..40, z 40..60, u 60..74, v 74..88, layer 88..100, face 100..103,
// water 103, item light 104, light + AO 105..115, paint 115..127, flowing water or raw source color 127.

import bevy_render::color_operations::srgb_to_linear;

// Packed `Paint` entries: sRGB RGB in bytes 0-2, the shade switch in bit 24 and the
// `BiomeTint` code (zero for none) in bits 25-26.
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

// Calibrate source terrain identically after expanding the mesh for editing.
fn terrain_color(srgb: vec3<f32>, bank: bool) -> vec4<f32> {
    // Source pigments are calibrated for a different lighting curve. A little
    // diffuse sky fill keeps dark green surfaces readable under PBR shadows.
    let pigment = srgb_to_linear(srgb);
    let lightness = dot(pigment, vec3<f32>(0.2126, 0.7152, 0.0722));
    let fill = vec3<f32>(1.06, 1.02, 0.94) * lightness;
    let albedo = mix(pigment, fill, 0.28) * 1.14;
    return vec4<f32>(albedo, select(1.0, 2.0, bank));
}

// Restores position, normal, UVs, signed light and paint exactly as the mesher encoded them.
fn unpack(vertex: VoxelInput) -> Unpacked {
    @if(EDITABLE_VOXEL) {
        var color = vec4<f32>(1.0);
        @if(EDITABLE_PAINT) {
            // Match the two reserved byte markers in IntoEditableMesh.
            let mode = round(vertex.color.a * 255.0);
            color = vec4<f32>(srgb_to_linear(vertex.color.rgb), vertex.color.a);
            if mode == 127.0 || mode == 128.0 {
                color = terrain_color(vertex.color.rgb, mode == 128.0);
            }
        }
        return Unpacked(vertex.position, vertex.normal, vertex.uv, vertex.uv_b, color, 0u);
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
    out.normal = face_normal(bits(w, 100u, 3u));

    // |uv_b.y| = 2 * light levels + AO brightness; the sign marks water and zero selects per-instance light.
    var ao_brightness = array<f32, 4>(0.45, 0.6, 0.8, 1.0);
    let level = bits(w, 105u, 10u);
    var light = 2.0 * f32(level >> 2u) + ao_brightness[level & 3u];
    if bits(w, 103u, 1u) == 1u {
        light = -light;
    }
    if bits(w, 104u, 1u) == 1u {
        light = 0.0;
    }
    // A negative layer, -(layer + 1), selects the fluid texture array for flowing water.
    let layer = f32(bits(w, 88u, 12u));
    let special = bits(w, 127u, 1u) == 1u;
    out.uv_b = vec2<f32>(select(layer, -layer - 1.0, special && light < 0.0), light);
    // For colored terrain, the 24-bit pigment occupies the cube UV payload.
    // Planar UVs remain seamless when matching faces merge across blocks.
    if special && light > 0.0 {
        let channels = bits(w, 60u, 24u);
        let srgb = unpack4x8unorm(channels).rgb;
        let material = paints[min(bits(w, 115u, 12u), arrayLength(&paints) - 1u)];
        // The grass tag selects a turf edge independently of the source pigment.
        // Alpha above one is a flat material marker, not a texture opacity.
        let bank = ((material >> 25u) & 3u) == 1u && out.normal.y < 0.5;
        out.color = terrain_color(srgb, bank);
        out.biome = 0u;
        let n = abs(out.normal);
        let u = select(out.position.x, out.position.z, n.x > 0.5);
        let v = select(-out.position.y, out.position.z, n.y > 0.5);
        out.uv = vec2<f32>(u, v) + vec2<f32>(8.0, 40.0);
        return out;
    }

    // Clamp so a corrupt index can never read past the palette. Paint is constant per quad,
    // so linearizing per vertex matches per-fragment conversion at a fraction of the cost.
    let paint = paints[min(bits(w, 115u, 12u), arrayLength(&paints) - 1u)];
    out.color = vec4<f32>(
        srgb_to_linear(vec3<f32>(f32(paint & 0xFFu), f32((paint >> 8u) & 0xFFu), f32((paint >> 16u) & 0xFFu)) / 255.0),
        f32((paint >> 24u) & 1u),
    );
    out.biome = (paint >> 25u) & 3u;
    return out;
}
