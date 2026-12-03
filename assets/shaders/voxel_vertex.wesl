// Forward vertex entry for packed voxel meshes; outputs Bevy's standard forward VertexOutput.

import super::voxel_packed::{PackedInput, unpack};
import bevy_pbr::render::{
    forward_io::VertexOutput,
    mesh_functions,
    view_transformations::position_world_to_clip,
};

// Decodes one packed vertex into world, clip and shading inputs for the forward pass.
@vertex
fn vertex(vertex: PackedInput) -> VertexOutput {
    var out: VertexOutput;
    let v = unpack(vertex.packed);
    let world_from_local = mesh_functions::get_world_from_local(vertex.instance_index);
    out.world_position = mesh_functions::mesh_position_local_to_world(world_from_local, vec4<f32>(v.position, 1.0));
    out.position = position_world_to_clip(out.world_position.xyz);
    // Zero normals (tilted faces) stay zero and are derived in the fragment stage.
    out.world_normal = mesh_functions::mesh_normal_local_to_world(v.normal, vertex.instance_index);
    @if(VERTEX_UVS_A)
    out.uv = v.uv;
    @if(VERTEX_UVS_B)
    out.uv_b = v.uv_b;
    @if(VERTEX_COLORS)
    out.color = v.color;
    @if(VERTEX_OUTPUT_INSTANCE_INDEX)
    out.instance_index = vertex.instance_index;
    @if(VISIBILITY_RANGE_DITHER)
    out.visibility_range_dither = mesh_functions::get_visibility_range_dither_level(
        vertex.instance_index, world_from_local[3]);
    return out;
}
