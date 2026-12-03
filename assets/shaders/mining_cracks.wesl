// Pixel-art damage overlay for the single block being mined.
import bevy_pbr::render::{
    forward_io::VertexOutput,
    mesh_functions::get_tag,
    mesh_view_bindings::globals,
};

@group(constants::MATERIAL_BIND_GROUP) @binding(0) var block_array: texture_2d_array<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(1) var block_sampler: sampler;
@group(constants::MATERIAL_BIND_GROUP) @binding(2) var<storage, read> animations: array<vec2<u32>>;
@group(constants::MATERIAL_BIND_GROUP) @binding(3) var cracks: texture_2d<f32>;

// The mask alpha stores the first visible stage (1..10), with zero for untouched pixels.
@fragment
fn fragment(in: VertexOutput) -> @location(0) vec4<f32> {
    // The two low color bytes carry the layer, leaving separate coordinates for each texture.
    let layer = vec2<u32>(round(in.color.rg * 255.0));
    let base = layer.x | (layer.y << 8u);
    let anim = animations[base];
    let frame = u32(globals.time * 1000.0) / max(anim.y, 1u) % max(anim.x, 1u);
    let alpha = textureSample(block_array, block_sampler, in.uv, i32(base + frame)).a;
    let pixel = vec2<i32>(fract(in.uv_b) * vec2<f32>(textureDimensions(cracks)));
    let age = u32(round(textureLoad(cracks, pixel, 0).a * 255.0));
    let cutoff = min(in.color.b, 0.5);
    if alpha < cutoff || age == 0u || age > get_tag(in.instance_index) {
        discard;
    }
    return vec4<f32>(0.018, 0.012, 0.008, 0.78);
}
