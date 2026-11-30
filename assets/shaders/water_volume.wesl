// Integrate the water inside each disjoint box, clipped by the scene depth.
// Transmissions multiply, so boxes can blend in any order without sorting.
import bevy_render::view::View;
import super::water_optics::{ray_origin, transmission, WATER_COLOR};

@group(0) @binding(0) var<uniform> view: View;
@if(MULTISAMPLED) @group(0) @binding(1) var scene_depth: texture_depth_multisampled_2d;
@if(!MULTISAMPLED) @group(0) @binding(1) var scene_depth: texture_depth_2d;

// Outward winding. Rasterizing only the exit faces visits each covered sample once.
const corners = array<u32, 36>(
    0,4,6, 0,6,2, 1,3,7, 1,7,5, 0,1,5, 0,5,4,
    2,6,7, 2,7,3, 0,2,3, 0,3,1, 4,5,7, 4,7,6,
);

struct VolumeVertex {
    @builtin(position) position: vec4<f32>,
    @location(0) exit_world: vec3<f32>,
    @location(1) @interpolate(flat) low: vec3<f32>,
    @location(2) @interpolate(flat) high: vec3<f32>,
}

@vertex
fn vertex(@builtin(vertex_index) i: u32, @location(0) low: vec3<f32>,
          @location(1) high: vec3<f32>) -> VolumeVertex {
    let mask = (vec3(corners[i]) & vec3(1u, 2u, 4u)) != vec3(0u);
    let corner = select(low, high, mask);
    var clip = view.clip_from_world * vec4(corner, 1.0);
    // The proxy supplies coverage only. Keep a water exit in front of the eye
    // even when it lies between the eye and the camera's near plane.
    clip.z = 0.5 * clip.w;
    return VolumeVertex(clip, corner, low, high);
}

@fragment
fn fragment(in: VolumeVertex, @if(MULTISAMPLED) @builtin(sample_index) sample_id: u32) -> @location(0) vec4<f32> {
    let ndc = ((in.position.xy - view.main_pass_viewport.xy) / view.main_pass_viewport.zw - 0.5) * vec2(2.0, -2.0);
    let eye = ray_origin(view, in.exit_world);
    // Proxy vertices bypass the near clip, so reject exits behind an orthographic eye.
    if view.clip_from_view[3][3] == 1.0 && dot(in.exit_world - view.world_position, view.world_from_view[2].xyz) >= 0.0 { discard; }
    let ray = in.exit_world - eye;
    // The exit is at ray parameter 1. A parallel axis cannot limit entry.
    let safe_ray = select(max(abs(ray), vec3(1e-10)), -max(abs(ray), vec3(1e-10)), ray < vec3(0.0));
    let entry_axes = min((in.low - eye) / safe_ray, (in.high - eye) / safe_ray);
    let entry = max(0.0, max(entry_axes.x, max(entry_axes.y, entry_axes.z)));
    @if(MULTISAMPLED) let depth = textureLoad(scene_depth, vec2<i32>(in.position.xy), i32(sample_id));
    @if(!MULTISAMPLED) let depth = textureLoad(scene_depth, vec2<i32>(in.position.xy), 0);
    var stop = 1.0;
    if depth > 0.0 {
        let hit = view.world_from_clip * vec4(ndc, depth, 1.0);
        stop = min(1.0, dot(hit.xyz / hit.w - eye, ray) / max(dot(ray, ray), 1e-20));
    }
    if stop <= entry { discard; }
    let path = length(ray) * (stop - entry);
    return vec4(WATER_COLOR, 1.0 - transmission(path));
}
