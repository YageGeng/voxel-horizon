// Forward, depth and shadow passes must sample the same side of a cutout edge.
struct VoxelOutput {
    @builtin(position) position: vec4<f32>,
    @if(!PREPASS_PIPELINE || NORMAL_PREPASS)
    @location(0) world_position: vec4<f32>,
    @if(!PREPASS_PIPELINE || NORMAL_PREPASS)
    @location(1) world_normal: vec3<f32>,
    // At an MSAA edge the pixel center can lie outside the triangle. Centroid
    // keeps tiled UVs inside its coverage without shading each sample separately.
    @if(!PREPASS_PIPELINE || MAY_DISCARD)
    @location(2) @interpolate(perspective, centroid) uv: vec2<f32>,
    @if(!PREPASS_PIPELINE || MAY_DISCARD)
    @location(3) uv_b: vec2<f32>,
    @if(!PREPASS_PIPELINE && VERTEX_COLORS)
    @location(4) color: vec4<f32>,
    @if(!PREPASS_PIPELINE)
    @location(5) @interpolate(flat) instance_index: u32,
    @if(UNCLIPPED_DEPTH_ORTHO_EMULATION)
    @location(6) unclipped_depth: f32,
}
