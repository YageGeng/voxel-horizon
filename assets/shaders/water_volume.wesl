// Composite submerged opaque geometry and sky before Bevy draws transparent surfaces.
import bevy_render::view::View;
import super::water_sharing::smooth_overlay;
import super::water_optics::ray_origin;
import super::water_surface::{sky_distance, surface_overlay, water_overlay};

@group(0) @binding(0)
var<uniform> view: View;

@if(MULTISAMPLED)
@group(0) @binding(1)
var scene_depth: texture_depth_multisampled_2d;

@if(RESOLVE)
@group(1) @binding(0)
var pixel_overlay: texture_2d<f32>;

@if(!MULTISAMPLED)
@group(0) @binding(1)
var scene_depth: texture_depth_2d;

// A single oversized triangle covers the current view's viewport.
@vertex
fn vertex(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    return vec4(vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u)) * 2.0 - 1.0, 0.0, 1.0);
}

// Reconstruct the finite camera ray, including the space before an orthographic near plane.
fn overlay(position: vec2<f32>, depth: f32) -> vec4<f32> {
    let ndc = ((position - view.main_pass_viewport.xy) / view.main_pass_viewport.zw - 0.5)
        * vec2(2.0, -2.0);
    let hit = view.world_from_clip * vec4(ndc, select(1.0, depth, depth > 0.0), 1.0);
    let end = hit.xyz / hit.w;
    if depth > 0.0 {
        return surface_overlay(view, end);
    }
    let eye = ray_origin(view, end);
    var direction = -view.world_from_view[2].xyz;
    if view.clip_from_view[3][3] != 1.0 {
        direction = normalize(end - eye);
    }
    return water_overlay(eye, direction * sky_distance(eye));
}

// Device depth is affine over a rasterized triangle. For the standard four-sample pattern,
// verify both the diagonal and the predicted x/y slopes against neighboring pixels.
// Other patterns can safely fall back when their slopes do not match.
@if(ESTIMATE)
fn coplanar(p: vec2<i32>, d: vec4<f32>) -> bool {
    let tolerance = max(max(d.x, d.y), max(d.z, d.w)) * 0.000008;
    if abs((d.x - d.y) + (d.w - d.z)) > tolerance {
        return false;
    }
    let a = d.y - d.x;
    let b = d.z - d.x;
    let gradient = vec2(8. * a - 4. * b, 4. * a + 8. * b) * 0.2;
    let next = vec2(
            textureLoad(scene_depth, p + vec2(1, 0), 0),
            textureLoad(scene_depth, p + vec2(0, 1), 0),
        );
    let prev = vec2(
            textureLoad(scene_depth, p - vec2(1, 0), 0),
            textureLoad(scene_depth, p - vec2(0, 1), 0),
        );
    return all(min(abs(next - d.xx - gradient), abs(d.xx - prev - gradient)) <= vec2(tolerance));
}

// Mark mixed coverage before integrating. Compare the endpoint spread in view-space blocks,
// since a fixed device-depth tolerance would classify distant silhouettes as smooth.
@if(ESTIMATE)
@fragment
fn estimate(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let p = vec2<i32>(position.xy);
    let d = vec4(
            textureLoad(scene_depth, p, 0),
            textureLoad(scene_depth, p, 1),
            textureLoad(scene_depth, p, 2),
            textureLoad(scene_depth, p, 3),
        );
    let lo = min(min(d.x, d.y), min(d.z, d.w));
    let hi = max(max(d.x, d.y), max(d.z, d.w));
    if lo != hi {
        let a = view.view_from_clip[2] * lo + view.view_from_clip[3];
        let b = view.view_from_clip[2] * hi + view.view_from_clip[3];
        if lo == 0.0 || (abs(a.z / a.w - b.z / b.w) > 0.0625 && !coplanar(p, d)) {
            return vec4(0., 0., 0., -1.);
        }
    }
    return overlay(position.xy, dot(d, vec4(0.25)));
}

// Retain each actual depth sample at silhouettes, optical edges and native sample counts other than four.
@if(!ESTIMATE)
@fragment
fn fragment(
    @builtin(position) position: vec4<f32>,
    @if(MULTISAMPLED)
    @builtin(sample_index) sample_id: u32,
) -> @location(0) vec4<f32> {
    let p = vec2<i32>(position.xy);
    @if(RESOLVE) {
        let cached = smooth_overlay(pixel_overlay, p, view.main_pass_viewport);
        if cached.a >= 0.0 {
            return cached;
        }
    }
    @if(MULTISAMPLED)
    let depth = textureLoad(scene_depth, p, i32(sample_id));
    @if(!MULTISAMPLED)
    let depth = textureLoad(scene_depth, p, 0);
    return overlay(position.xy, depth);
}
