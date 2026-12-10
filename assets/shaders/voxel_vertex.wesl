// Shared vertex entry for forward rendering, depth prepasses and shadows.

import voxel_render::voxel_biome::biome_color;
import super::voxel_io::VoxelOutput;
import super::voxel_packed::{VoxelInput, unpack};
import bevy_pbr::render::{mesh_functions, view_transformations::position_world_to_clip};

// [strength, threshold] of each block array layer's emission; zero for layers that do not glow.
@if(!PREPASS_PIPELINE && VOXEL_EMISSION)
@group(constants::MATERIAL_BIND_GROUP) @binding(110)
var<storage, read> layer_emission: array<vec2<f32>>;

// Both packed and editable meshes use the same clip positions and texture coordinates.
@vertex
fn vertex(vertex: VoxelInput) -> VoxelOutput {
    var out: VoxelOutput;
    let v = unpack(vertex);
    let world_from_local = mesh_functions::get_world_from_local(vertex.instance_index);
    let world_position = mesh_functions::mesh_position_local_to_world(
            world_from_local,
            vec4<f32>(v.position, 1.0),
        );
    out.position = position_world_to_clip(world_position.xyz);
    // Keep the original shadow depth on devices that emulate unclipped orthographic depth.
    @if(UNCLIPPED_DEPTH_ORTHO_EMULATION) {
        out.unclipped_depth = out.position.z;
        out.position.z = min(out.position.z, 1.0);
    }
    // Prepass meshes write their own motion; static terrain's previous transform is its
    // current one, so it moves with the camera alone.
    @if(PREPASS_PIPELINE && MOTION_VECTOR_PREPASS) {
        out.world_position = world_position;
        let previous = mesh_functions::get_previous_world_from_local(vertex.instance_index);
        out.previous_world_position = mesh_functions::mesh_position_local_to_world(
                previous,
                vec4<f32>(v.position, 1.0),
            );
    }
    // Zero normals (tilted faces) stay zero and are derived in the fragment stage.
    @if(!PREPASS_PIPELINE) {
        out.world_position = world_position;
        out.world_normal = mesh_functions::mesh_normal_local_to_world(v.normal, vertex.instance_index);
    }
    @if(!PREPASS_PIPELINE || MAY_DISCARD) {
        // A tile spans 0..N, even when its corners are rotated. Repeat maps an
        // inclusive edge at exactly N back to zero. Inset only integer endpoints
        // by 1/32 of a packed UV step, leaving fractional cuts and interior repeats intact.
        let inset = 1.0 / 8192.0;
        let edge = select(v.uv + inset, v.uv - inset, v.uv > vec2(0.0));
        out.uv = select(v.uv, edge, v.uv == floor(v.uv));
        out.uv_b = v.uv_b;
    }
    @if(!PREPASS_PIPELINE && VERTEX_COLORS) {
        out.color = v.color;
        // Terrain takes the biome color where the map has one; item models (zero light)
        // keep their fixed tint wherever they are drawn.
        if v.biome != 0u && v.uv_b.y != 0.0 {
            let biome = biome_color(world_position.xz, v.biome);
            out.color = vec4<f32>(mix(v.color.rgb, biome.rgb, biome.a), v.color.a);
        }
    }
    @if(!PREPASS_PIPELINE)
    out.instance_index = vertex.instance_index;
    // Emission is constant per layer, so it is read once per vertex rather than per
    // fragment. Flowing water (negative layers) never glows.
    @if(!PREPASS_PIPELINE && VOXEL_EMISSION) {
        out.emission = 0u;
        if v.uv_b.x >= 0.0 {
            // Clamped so a layer past the table never reads out of bounds.
            let layer = min(u32(v.uv_b.x + 0.5), arrayLength(&layer_emission) - 1u);
            out.emission = pack2x16float(layer_emission[layer]);
        }
    }
    return out;
}
