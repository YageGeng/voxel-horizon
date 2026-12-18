import super::turf::turf_layer;

// Forward, depth and shadow passes must sample the same side of a cutout edge.
struct VoxelOutput {
    @builtin(position) position: vec4<f32>,
    // The flat plane offset is identical for every triangle of the same block face.
    @if(MAY_DISCARD && !VOXEL_PLANT)
    @location(10) @interpolate(flat) horizon: vec3<f32>,
    // Prepass motion vectors compare this frame's and last frame's world positions.
    @if(!PREPASS_PIPELINE || MOTION_VECTOR_PREPASS || MAY_DISCARD)
    @location(0) world_position: vec4<f32>,
    // Masked depth and shadow draws need the same transformed normal to identify turf tops.
    @if(!PREPASS_PIPELINE || MAY_DISCARD)
    @location(1) world_normal: vec3<f32>,
    // At an MSAA edge the pixel center can lie outside the triangle. Centroid
    // keeps tiled UVs inside its coverage without shading each sample separately.
    @if(!PREPASS_PIPELINE || MAY_DISCARD)
    @location(2) @interpolate(perspective, centroid) uv: vec2<f32>,
    @if(!PREPASS_PIPELINE || MAY_DISCARD)
    @location(3) uv_b: vec2<f32>,
    @if(!PREPASS_PIPELINE && VERTEX_COLORS)
    @location(4) color: vec4<f32>,
    // Carry a constant role across the quad. Interpolating vertex colors would
    // produce a gradient wherever the mesh crosses a biome boundary.
    // Packed prepasses have no color output, but still need the face's paint role.
    @if((!PREPASS_PIPELINE && VERTEX_COLORS) || (PREPASS_PIPELINE && MAY_DISCARD))
    @location(9) @interpolate(flat) biome: u32,
    @if(!PREPASS_PIPELINE)
    @location(5) @interpolate(flat) instance_index: u32,
    @if(UNCLIPPED_DEPTH_ORTHO_EMULATION)
    @location(6) unclipped_depth: f32,
    @if(PREPASS_PIPELINE && MOTION_VECTOR_PREPASS)
    @location(7) previous_world_position: vec4<f32>,
    // [strength, threshold] of the face's block layer as two packed halves; zero for faces
    // that do not glow. Constant over a face.
    @if(!PREPASS_PIPELINE && VOXEL_EMISSION)
    @location(8) @interpolate(flat) emission: u32,
    // Reserve independent water locations so a masked blend can also carry the horizon.
    @if(!PREPASS_PIPELINE && VOXEL_BLEND)
    @location(12) current: vec4<f32>,
    @if(!PREPASS_PIPELINE && VOXEL_BLEND)
    @location(13) @interpolate(flat) still_layer: i32,
}

// Recover the same logical base before looking up animation in color, depth and shadow passes.
// Interpolation can turn 3.0 into 2.9999. Round and clamp to the logical table, not a page.
fn block_base(in: VoxelOutput, last_layer: u32) -> u32 {
    let base = min(u32(in.uv_b.x + 0.5), last_layer);
    @if(!VOXEL_BLEND && !VOXEL_PLANT && (VERTEX_COLORS || PREPASS_PIPELINE)) {
        // Shared items read instance lighting and carry zero here, even on upward-facing quads.
        if in.uv_b.y > 0.0 {
            return turf_layer(base, in.world_position.xyz, in.biome, in.world_normal.y);
        }
    }
    return base;
}
