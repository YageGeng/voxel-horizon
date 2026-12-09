// Prepass and shadow fragment stage. Only alpha-tested draws sample the texture for
// coverage, and cutout shadows use the first animation frame. Items in the camera prepass
// also write their motion vectors.

import super::voxel_io::VoxelOutput;
import bevy_pbr::prepass::io::FragmentOutput;
@if(MOTION_VECTOR_PREPASS)
import bevy_pbr::prepass::bindings::previous_view_uniforms;
@if(MOTION_VECTOR_PREPASS)
import bevy_pbr::render::mesh_view_bindings::view;
@if(MOTION_VECTOR_PREPASS)
import voxel_render::screen_motion::screen_motion;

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
    // The same unjittered screen motion Bevy's own prepass writes, so TAA treats items like
    // any other moving mesh.
    @if(MOTION_VECTOR_PREPASS) {
        let current = view.unjittered_clip_from_world * in.world_position;
        let previous = previous_view_uniforms.unjittered_clip_from_world * in.previous_world_position;
        out.motion_vector = screen_motion(current, previous);
    }
    return out;
}
@else
@fragment
fn fragment(in: VoxelOutput) {
    discard_transparent(in);
}
