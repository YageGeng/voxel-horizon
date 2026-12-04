// Shared vertex entry for forward rendering, depth prepasses and shadows.

import super::voxel_io::VoxelOutput;
import super::voxel_packed::{VoxelInput, unpack};
import bevy_pbr::render::{mesh_functions, view_transformations::position_world_to_clip};

// Grass, foliage and water colors around the streaming anchor (`BiomeMap`), one texel every
// BIOME_SPACING blocks on a wrapping BIOME_SIZE grid. Unwritten texels are transparent.
@group(constants::MATERIAL_BIND_GROUP) @binding(105)
var biome_map: texture_2d_array<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(106)
var biome_sampler: sampler;

// Must match `BiomeMap::SPACING` and `BiomeMap::SIZE`.
const BIOME_SPACING: f32 = 4.0;
const BIOME_SIZE: f32 = 256.0;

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
    // Zero normals (tilted faces) stay zero and are derived in the fragment stage.
    @if(!PREPASS_PIPELINE || NORMAL_PREPASS) {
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
            let uv = (world_position.xz / BIOME_SPACING + 0.5) / BIOME_SIZE;
            let biome = textureSampleLevel(biome_map, biome_sampler, uv, i32(v.biome - 1u), 0.0);
            out.color = vec4<f32>(mix(v.color.rgb, biome.rgb, biome.a), v.color.a);
        }
    }
    @if(!PREPASS_PIPELINE)
    out.instance_index = vertex.instance_index;
    return out;
}
