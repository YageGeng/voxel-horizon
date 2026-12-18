// Pixel-art damage overlay for the single block being mined.
import super::block_pages::{frame_layer, load_block, sample_block};
import super::turf::turf_layer;
import bevy_pbr::render::{
    forward_io::VertexOutput,
    mesh_functions::get_tag,
    mesh_view_bindings::globals,
};

@group(constants::MATERIAL_BIND_GROUP) @binding(0) var block_array: texture_2d_array<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(1) var block_sampler: sampler;
@group(constants::MATERIAL_BIND_GROUP) @binding(2) var<storage, read> animations: array<vec2<u32>>;
@group(constants::MATERIAL_BIND_GROUP) @binding(3) var extra_array: texture_2d_array<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(4) var<uniform> normal_offset: f32;

// The mesh tag is the array layer of the current destroy stage texture; its opaque pixels are cracks.
@fragment
fn fragment(in: VertexOutput) -> @location(0) vec4<f32> {
    // The two low color bytes carry the layer, leaving separate coordinates for each texture.
    let layer = vec2<u32>(round(in.color.rg * 255.0));
    // The fourth byte carries the world paint role, independent of the third byte's cutoff.
    let biome = u32(round(in.color.a * 255.0));
    // Undo the decal lift for the cell hash so a half-height top rounds just like the visible mesh.
    let world = in.world_position.xyz - in.world_normal * normal_offset;
    let base = turf_layer(layer.x | (layer.y << 8u), world, biome, in.world_normal.y);
    // The animated base and the selected damage stage need independent page addresses.
    let surface = frame_layer(base, animations[base], globals.time);
    let alpha = sample_block(block_array, extra_array, block_sampler, surface, in.uv, dpdx(in.uv), dpdy(in.uv)).a;
    let stage = get_tag(in.instance_index);
    let damage = frame_layer(stage, animations[stage], globals.time);
    let pixel = vec2<i32>(fract(in.uv_b) * vec2<f32>(textureDimensions(block_array)));
    let crack = load_block(block_array, extra_array, damage, pixel, 0).a;
    let cutoff = min(in.color.b, 0.5);
    if alpha < cutoff || crack < 0.5 {
        discard;
    }
    return vec4<f32>(0.018, 0.012, 0.008, 0.78);
}
