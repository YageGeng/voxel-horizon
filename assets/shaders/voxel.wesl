// Voxel forward fragment shader: samples the block texture array (with
// frame animation) and hands the result to Bevy's PBR lighting.

import bevy_pbr::render::{
    forward_io::{VertexOutput, FragmentOutput},
    mesh_view_bindings::globals,
    pbr_fragment::pbr_input_from_standard_material,
    pbr_functions::{alpha_discard, apply_pbr_lighting, main_pass_post_lighting_processing},
};

@group(constants::MATERIAL_BIND_GROUP) @binding(100)
var block_array: texture_2d_array<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(101)
var block_sampler: sampler;

@fragment
fn fragment(
    in: VertexOutput,
    @builtin(front_facing) is_front: bool,
) -> FragmentOutput {
    var pbr_input = pbr_input_from_standard_material(in, is_front);

    // UV_1.x holds the base array layer, UV_1.y packs frames | frame_ms << 8.
    // Interpolation can turn 3.0 into 2.9999, so round before truncating.
    let packed = u32(in.uv_b.y + 0.5);
    let frames = max(packed & 0xffu, 1u);
    let frame_ms = max(packed >> 8u, 1u);
    let frame = (u32(globals.time * 1000.0) / frame_ms) % frames;
    let layer = i32(u32(in.uv_b.x + 0.5) + frame);
    let texel = textureSample(block_array, block_sampler, in.uv, layer);

    // Vertex colour carries ambient occlusion.
    pbr_input.material.base_color = alpha_discard(
        pbr_input.material.flags,
        pbr_input.material.alpha_cutoff,
        texel * in.color,
    );

    var out: FragmentOutput;
    out.color = apply_pbr_lighting(pbr_input);
    out.color = main_pass_post_lighting_processing(pbr_input, out.color);
    return out;
}
