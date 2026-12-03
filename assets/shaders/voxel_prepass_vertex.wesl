// Prepass and shadow vertex entry for packed voxel meshes; outputs Bevy's prepass VertexOutput.

import super::voxel_packed::{PackedInput, unpack};
import bevy_pbr::{
    prepass::io::VertexOutput,
    render::{mesh_functions, view_transformations::position_world_to_clip},
};

// Decodes one packed vertex into the depth, shadow and optional prepass outputs.
@vertex
fn vertex(vertex: PackedInput) -> VertexOutput {
    var out: VertexOutput;
    let v = unpack(vertex.packed);
    let world_from_local = mesh_functions::get_world_from_local(vertex.instance_index);
    out.world_position = mesh_functions::mesh_position_local_to_world(world_from_local, vec4<f32>(v.position, 1.0));
    out.position = position_world_to_clip(out.world_position.xyz);
    // Directional shadows clamp depth instead of clipping when the device cannot disable depth clipping.
    @if(UNCLIPPED_DEPTH_ORTHO_EMULATION) {
        out.unclipped_depth = out.position.z;
        out.position.z = min(out.position.z, 1.0);
    }
    @if(VERTEX_UVS_A)
    out.uv = v.uv;
    @if(VERTEX_UVS_B)
    out.uv_b = v.uv_b;
    @if(NORMAL_PREPASS_OR_DEFERRED_PREPASS)
    out.world_normal = mesh_functions::mesh_normal_local_to_world(v.normal, vertex.instance_index);
    @if(VERTEX_COLORS)
    out.color = v.color;
    @if(MOTION_VECTOR_PREPASS)
    out.previous_world_position = mesh_functions::mesh_position_local_to_world(
        mesh_functions::get_previous_world_from_local(vertex.instance_index),
        vec4<f32>(v.position, 1.0),
    );
    @if(VERTEX_OUTPUT_INSTANCE_INDEX)
    out.instance_index = vertex.instance_index;
    @if(VISIBILITY_RANGE_DITHER)
    out.visibility_range_dither = mesh_functions::get_visibility_range_dither_level(
        vertex.instance_index, world_from_local[3]);
    return out;
}
