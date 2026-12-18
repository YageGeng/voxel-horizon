// Shared vertex entry for forward rendering, depth prepasses and shadows.

import super::voxel_io::VoxelOutput;
@if(MAY_DISCARD && !VOXEL_PLANT)
import bevy_pbr::render::mesh_view_bindings::view;
@if(VOXEL_PLANT)
import super::plant::{PlantInput, PlantVertex, plant_vertex};
@if(VOXEL_WIND)
import voxel_render::water_optics::sky_light;
@if(VOXEL_WIND)
import super::foliage_wind::gust;
import super::voxel_packed::{VoxelInput, unpack};
import bevy_pbr::render::{mesh_functions, view_transformations::position_world_to_clip};

// [strength, threshold] of each block array layer's emission; zero for layers that do not glow.
@if(!PREPASS_PIPELINE && VOXEL_EMISSION)
@group(constants::MATERIAL_BIND_GROUP) @binding(110)
var<storage, read> layer_emission: array<vec2<f32>>;

// Crossed stems use an unshaded, inclined face with v=1 at the root. A
// traveling gust shares its phase along a row, with a weaker crosswind ripple.
@if(VOXEL_WIND)
fn bend(world: vec4<f32>, stem: f32, velocity: vec2<f32>, phase: f32) -> vec4<f32> {
    if stem <= 0.0 {
        return world;
    }
    let offset = gust(world.xz, velocity, phase, 0.013) * (stem * stem);
    return world + vec4(offset.x, -0.5 * dot(offset, offset), offset.y, 0.0);
}

// Plant volumes need grid coordinates in every pass, including shadow views.
@if(VOXEL_PLANT)
@vertex
fn vertex(input: PlantInput) -> PlantVertex {
    return plant_vertex(input);
}

// Both packed and editable meshes use the same clip positions and texture coordinates.
@else
@vertex
fn vertex(vertex: VoxelInput) -> VoxelOutput {
    var out: VoxelOutput;
    let v = unpack(vertex);
    let world_from_local = mesh_functions::get_world_from_local(vertex.instance_index);
    var world_position = mesh_functions::mesh_position_local_to_world(
            world_from_local,
            vec4<f32>(v.position, 1.0),
        );
    @if(VOXEL_WIND) {
        let stem = select(0.0, saturate(1.0 - v.uv.y),
            v.uv_b.y > 0.0 && v.color.a < 0.5 && dot(v.normal, v.normal) < 0.1);
        world_position = bend(world_position, stem, sky_light.air.xy, sky_light.beam.w);
    }
    @if(MAY_DISCARD && !VOXEL_PLANT) {
        // Mesh tags on the retiring ring carry a radius and a solid-face flag.
        // Non-terrain models and orthographic shadow cameras keep full coverage.
        // Depth-only cutouts also need the position for the continuous radial mask.
        out.world_position = world_position;
        let tag = mesh_functions::get_tag(vertex.instance_index);
        out.horizon = vec3(0.0);
        if (tag & 0x80000000u) != 0u {
            out.horizon.y = f32((tag >> 16u) & 1u);
            if view.clip_from_view[3].w == 0.0 {
                out.horizon.x = f32(tag & 0xffffu);
            }
        }
    }
    out.position = position_world_to_clip(world_position.xyz);
    // Keep the original shadow depth on devices that emulate unclipped orthographic depth.
    @if(UNCLIPPED_DEPTH_ORTHO_EMULATION) {
        out.unclipped_depth = out.position.z;
        out.position.z = min(out.position.z, 1.0);
    }
    // Static terrain moves only with the camera. Crossed stems have their own motion.
    @if(PREPASS_PIPELINE && MOTION_VECTOR_PREPASS) {
        out.world_position = world_position;
        let previous = mesh_functions::get_previous_world_from_local(vertex.instance_index);
        out.previous_world_position = mesh_functions::mesh_position_local_to_world(
                previous,
                vec4<f32>(v.position, 1.0),
            );
        @if(VOXEL_WIND) {
            let previous_stem = select(0.0, saturate(1.0 - v.uv.y),
                v.uv_b.y > 0.0 && v.color.a < 0.5 && dot(v.normal, v.normal) < 0.1);
            let last = sky_light.previous_wind;
            out.previous_world_position = bend(out.previous_world_position, previous_stem, last.xy, last.w);
        }
    }
    @if(!PREPASS_PIPELINE)
    out.world_position = world_position;
    @if(!PREPASS_PIPELINE || MAY_DISCARD) {
        // Masked coverage needs the same world normal as color. Tilted faces keep zero.
        out.world_normal = mesh_functions::mesh_normal_local_to_world(v.normal, vertex.instance_index);
        @if(MAY_DISCARD && !VOXEL_PLANT) {
            // Measure the face plane before perspective interpolation loses low bits.
            out.horizon.z = dot(round(abs(out.world_normal)), world_position.xyz - view.world_position);
        }
        // A tile spans 0..N, even when its corners are rotated. Repeat maps an
        // inclusive edge at exactly N back to zero. Inset only integer endpoints
        // by 1/32 of a packed UV step, leaving fractional cuts and interior repeats intact.
        let inset = 1.0 / 8192.0;
        let edge = select(v.uv + inset, v.uv - inset, v.uv > vec2(0.0));
        out.uv = select(v.uv, edge, v.uv == floor(v.uv));
        out.uv_b = v.uv_b;
    }
    @if(!PREPASS_PIPELINE && VOXEL_BLEND) {
        out.current = v.current;
        // A negative layer marks a wall, whose smoothly bent normal can point
        // upward near the fold without turning that wall into a shallow bank.
        let wall = dot(v.normal.xz, v.normal.xz) > 0.5;
        out.still_layer = select(1, -1, wall) * i32(v.still_layer);
        if v.still_layer != 0u {
            // One chunk spans an integral number of wave and sprite periods.
            // Interpolate small coordinates without moving either side of a seam.
            out.uv = v.position.xz;
            let pitch = -v.current.y;
            let n = vec3(v.current.x * pitch, 1.0 - pitch, v.current.z * pitch);
            // Only isolated vertical corners can have a cancelling horizontal gradient.
            if dot(n, n) > 1e-5 {
                out.world_normal = mesh_functions::mesh_normal_local_to_world(normalize(n), vertex.instance_index);
            }
        }
    }
    @if(!PREPASS_PIPELINE && VERTEX_COLORS)
    out.color = v.color;
    // Prepasses also distinguish turf from plain faces that use the very same texture.
    @if((!PREPASS_PIPELINE && VERTEX_COLORS) || (PREPASS_PIPELINE && MAY_DISCARD))
    out.biome = v.biome;
    @if(!PREPASS_PIPELINE)
    out.instance_index = vertex.instance_index;
    // Emission is constant per layer, so it is read once per vertex rather than per
    // fragment. Flowing water (negative layers) never glows.
    @if(!PREPASS_PIPELINE && VOXEL_EMISSION) {
        out.emission = 0u;
        // A solid plant voxel has its own pigment and no emissive texture layer.
        if v.uv_b.x >= 0.0 && (v.biome & 0x10000u) == 0u {
            // Clamped so a layer past the table never reads out of bounds.
            let layer = min(u32(v.uv_b.x + 0.5), arrayLength(&layer_emission) - 1u);
            out.emission = pack2x16float(layer_emission[layer]);
        }
    }
    return out;
}
