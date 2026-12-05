// Only alpha-tested draws need a texture sample to determine shadow coverage.
// Cutout shadows use the first animation frame.

import super::voxel_io::VoxelOutput;
import bevy_pbr::prepass::io::FragmentOutput;

@group(constants::MATERIAL_BIND_GROUP) @binding(100)
var block_array: texture_2d_array<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(101)
var block_sampler: sampler;

// Opaque draws may still need a fragment stage for emulated depth.
fn discard_transparent(in: VoxelOutput) {
    @if(MAY_DISCARD && VERTEX_UVS_A && VERTEX_UVS_B) {
        // A negative layer is flowing water in the fluid array; like still water, whose
        // texels are under half opaque, it casts no shadow.
        if in.uv_b.x < 0.0 {
            discard;
        }
        let texel = textureSample(block_array, block_sampler, in.uv, i32(in.uv_b.x + 0.5));
        if texel.a < 0.5 {
            discard;
        }
    }
}

@if(PREPASS_FRAGMENT)
@fragment
fn fragment(in: VoxelOutput) -> FragmentOutput {
    discard_transparent(in);
    var out: FragmentOutput;
    @if(UNCLIPPED_DEPTH_ORTHO_EMULATION)
    out.frag_depth = in.unclipped_depth;
    return out;
}
@else
@fragment
fn fragment(in: VoxelOutput) {
    discard_transparent(in);
}
