// Composite submerged opaque geometry and sky before Bevy draws transparent surfaces.
import bevy_render::view::View;
import super::water_optics::ray_origin;
import super::water_surface::{water_overlay, surface_overlay, sky_distance};

@group(0) @binding(0) var<uniform> view: View;
@if(MULTISAMPLED) @group(0) @binding(1) var scene_depth: texture_depth_multisampled_2d;
@if(!MULTISAMPLED) @group(0) @binding(1) var scene_depth: texture_depth_2d;

// A single oversized triangle covers the current view's viewport.
@vertex
fn vertex(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    return vec4(vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u)) * 2.0 - 1.0, 0.0, 1.0);
}

// Reconstruct the finite camera ray, including the space before an orthographic near plane.
@fragment
fn fragment(@builtin(position) position: vec4<f32>, @if(MULTISAMPLED) @builtin(sample_index) sample_id: u32) -> @location(0) vec4<f32> {
    let ndc = ((position.xy - view.main_pass_viewport.xy) / view.main_pass_viewport.zw - 0.5) * vec2(2.0, -2.0);
    @if(MULTISAMPLED) let depth = textureLoad(scene_depth, vec2<i32>(position.xy), i32(sample_id));
    @if(!MULTISAMPLED) let depth = textureLoad(scene_depth, vec2<i32>(position.xy), 0);
    let hit = view.world_from_clip * vec4(ndc, select(1.0, depth, depth > 0.0), 1.0);
    let end = hit.xyz / hit.w;
    if depth > 0.0 { return surface_overlay(view, end); }
    let eye = ray_origin(view, end);
    var direction = -view.world_from_view[2].xyz;
    if view.clip_from_view[3][3] != 1.0 { direction = normalize(end - eye); }
    return water_overlay(eye, direction * sky_distance(eye));
}
