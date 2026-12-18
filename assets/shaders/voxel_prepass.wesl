// Prepass and shadow fragment stage. Only alpha-tested draws sample the texture for
// coverage, using the same clock and frame as the visible pass. Items in the camera prepass
// also write their motion vectors.

import super::voxel_io::{VoxelOutput, block_base};
import super::block_pages::{frame_layer, sample_block};
import bevy_render::globals::Globals;
@if(MAY_DISCARD && !VOXEL_PLANT)
import super::horizon_transition::face_margin;
@if(VOXEL_PLANT)
import super::plant::{PlantVertex, trace_plant};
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
@group(constants::MATERIAL_BIND_GROUP) @binding(102)
var<storage, read> animations: array<vec2<u32>>;
@group(constants::MATERIAL_BIND_GROUP) @binding(132)
var extra_array: texture_2d_array<f32>;
// Bevy's prepass view layout exposes the same Globals buffer at 1 instead of forward's 11.
@group(0) @binding(1) var<uniform> prepass_globals: Globals;

// Opaque draws may still need a fragment stage for emulated depth.
fn discard_transparent(in: VoxelOutput) {
    @if(MAY_DISCARD && !VOXEL_PLANT) {
        // Use the same flat plane as color so depth and motion retire the same pixels.
        if face_margin(in.position, in.world_position.xyz, in.world_normal, in.horizon.z, in.horizon.x) <= 0.0 {
            discard;
        }
    }
    @if(MAY_DISCARD && VERTEX_UVS_A && VERTEX_UVS_B) {
        // A negative layer is flowing water in the fluid array; like still water, whose
        // texels are under half opaque, it casts no shadow.
        if in.uv_b.x < 0.0 {
            discard;
        }
        // The visible top can have its own animation and alpha on a different page.
        let base = block_base(in, arrayLength(&animations) - 1u);
        let layer = frame_layer(base, animations[base], prepass_globals.time);
        let texel = sample_block(block_array, extra_array, block_sampler, layer, in.uv, dpdx(in.uv), dpdy(in.uv));
        if texel.a < 0.5 {
            discard;
        }
    }
}

// Even depth-only cascades must write the hit depth instead of the exit shell.
@if(VOXEL_PLANT)
struct PlantPrepass {
    @builtin(frag_depth) depth: f32,
    @if(NORMAL_PREPASS)
    @location(0) normal: vec4<f32>,
    @if(MOTION_VECTOR_PREPASS)
    @location(1) motion_vector: vec2<f32>,
}

// Reproject the same filled cell at its old displacement, with a fixed root.
@if(VOXEL_PLANT)
@fragment
fn fragment(v: PlantVertex) -> PlantPrepass {
    let hit = trace_plant(v);
    var out: PlantPrepass;
    out.depth = hit.depth;
    @if(NORMAL_PREPASS)
    out.normal = vec4(hit.normal * 0.5 + 0.5, 1.0);
    @if(MOTION_VECTOR_PREPASS) {
        let local = hit.position - v.root;
        let offset = (v.previous_shear - v.axes.zw) * local.y;
        let last = v.previous_root + local + vec3(offset.x, 0.0, offset.y);
        let current = view.unjittered_clip_from_world * vec4(hit.position, 1.0);
        let previous = previous_view_uniforms.unjittered_clip_from_world * vec4(last, 1.0);
        out.motion_vector = screen_motion(current, previous);
    }
    return out;
}

@if(PREPASS_FRAGMENT && !VOXEL_PLANT)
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
@if(!PREPASS_FRAGMENT && !VOXEL_PLANT)
@fragment
fn fragment(in: VoxelOutput) {
    discard_transparent(in);
}
