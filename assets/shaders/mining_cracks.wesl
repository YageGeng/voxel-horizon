// Pixel-art damage overlay for the single block being mined.
import bevy_pbr::render::{
    forward_io::VertexOutput,
    mesh_functions::get_tag,
    mesh_view_bindings::globals,
};

@group(constants::MATERIAL_BIND_GROUP) @binding(0) var block_array: texture_2d_array<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(1) var block_sampler: sampler;
@group(constants::MATERIAL_BIND_GROUP) @binding(2) var<storage, read> animations: array<vec2<u32>>;

// The mesh tag is the array layer of the current destroy stage texture; its opaque pixels are cracks.
@fragment
fn fragment(in: VertexOutput) -> @location(0) vec4<f32> {
    // The two low color bytes carry the layer, leaving separate coordinates for each texture.
    let layer = vec2<u32>(round(in.color.rg * 255.0));
    let base = layer.x | (layer.y << 8u);
    let anim = animations[base];
    let frame = u32(globals.time * 1000.0) / max(anim.y, 1u) % max(anim.x, 1u);
    let alpha = textureSample(block_array, block_sampler, in.uv, i32(base + frame)).a;
    let pixel = vec2<i32>(fract(in.uv_b) * vec2<f32>(textureDimensions(block_array)));
    let crack = textureLoad(block_array, pixel, i32(get_tag(in.instance_index)), 0).a;
    let cutoff = min(in.color.b, 0.5);
    if alpha < cutoff || crack < 0.5 {
        discard;
    }
    return vec4<f32>(0.018, 0.012, 0.008, 0.78);
}
