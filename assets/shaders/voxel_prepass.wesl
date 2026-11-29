// Voxel prepass and shadow fragment shader: discards transparent texels so
// leaves cast cut-out shadows. Uses the first animation frame only.

import bevy_pbr::prepass::io::{VertexOutput, FragmentOutput};

@group(constants::MATERIAL_BIND_GROUP) @binding(100)
var block_array: texture_2d_array<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(101)
var block_sampler: sampler;

fn discard_transparent(in: VertexOutput) {
@if(VERTEX_UVS_A && VERTEX_UVS_B) {
    let texel = textureSample(block_array, block_sampler, in.uv, i32(in.uv_b.x + 0.5));
    if texel.a < 0.5 {
        discard;
    }
}
}

@if(PREPASS_FRAGMENT)
@fragment
fn fragment(
    in: VertexOutput,
    @builtin(front_facing) is_front: bool,
) -> FragmentOutput {
    discard_transparent(in);
    var out: FragmentOutput;
@if(NORMAL_PREPASS)
    out.normal = vec4(in.world_normal * 0.5 + vec3(0.5), 1.0);
    return out;
}
@else
@fragment
fn fragment(in: VertexOutput) {
    discard_transparent(in);
}
