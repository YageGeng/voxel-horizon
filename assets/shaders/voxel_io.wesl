// Forward, depth and shadow passes must sample the same side of a cutout edge.
struct VoxelOutput {
    @builtin(position) position: vec4<f32>,
    // The outer ring shares its radius and solid-face flag across both camera passes.
    @if(MAY_DISCARD && !VOXEL_PLANT)
    @location(10) @interpolate(flat) horizon: vec2<f32>,
    // Prepass motion vectors compare this frame's and last frame's world positions.
    @if(!PREPASS_PIPELINE || MOTION_VECTOR_PREPASS || MAY_DISCARD)
    @location(0) world_position: vec4<f32>,
    @if(!PREPASS_PIPELINE)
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
    @if(!PREPASS_PIPELINE && VERTEX_COLORS)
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
