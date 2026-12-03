// Only alpha-tested draws need a texture sample to determine shadow coverage.
// Cutout shadows use the first animation frame.

import super::voxel_io::VoxelOutput;
@if(NORMAL_PREPASS)
import super::voxel_normal::surface_normal;
import bevy_pbr::prepass::io::FragmentOutput;

@group(constants::MATERIAL_BIND_GROUP) @binding(100)
var block_array: texture_2d_array<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(101)
var block_sampler: sampler;

// Opaque draws may still need a fragment stage for normals or emulated depth.
fn discard_transparent(in: VoxelOutput) {
    @if(MAY_DISCARD && VERTEX_UVS_A && VERTEX_UVS_B) {
        let texel = textureSample(block_array, block_sampler, in.uv, i32(in.uv_b.x + 0.5));
        if texel.a < 0.5 {
            discard;
        }
    }
}

@if(PREPASS_FRAGMENT)
@fragment
fn fragment(in: VoxelOutput, @builtin(front_facing) is_front: bool) -> FragmentOutput {
    @if(NORMAL_PREPASS)
    let normal = surface_normal(in.world_normal, in.world_position.xyz, is_front);
    discard_transparent(in);
    var out: FragmentOutput;
    @if(UNCLIPPED_DEPTH_ORTHO_EMULATION)
    out.frag_depth = in.unclipped_depth;
    @if(NORMAL_PREPASS)
    out.normal = vec4(normal * 0.5 + vec3(0.5), 1.0);
    return out;
}
@else
@fragment
fn fragment(in: VoxelOutput) {
    discard_transparent(in);
}
