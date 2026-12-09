// Motion vectors of terrain, which never draws into the prepass. Runs after the opaque pass,
// before the scene depth is copied over the prepass depth: wherever the prepass already drew
// the nearest surface (an item or another prepass mesh) its own motion stays; elsewhere the
// nearest surface is static terrain or sky and moves only with the camera.
import bevy_core_pipeline::fullscreen_vertex_shader::FullscreenVertexOutput;
import voxel_render::screen_motion::screen_motion;

// Where a pixel's clip position, built from its jittered depth, lands in this frame's and last
// frame's unjittered clip space; mirrors `Reprojection` in voxel-render.
struct Reprojection {
    current_from_clip: mat4x4<f32>,
    previous_from_clip: mat4x4<f32>,
}

@group(0) @binding(0) var<uniform> reprojection: Reprojection;
// Depth of the whole opaque scene.
@group(0) @binding(1) var scene_depth: texture_depth_2d;
// Depth of what the prepass drew; zero (the far plane) where it drew nothing.
@group(0) @binding(2) var entity_depth: texture_depth_2d;

// Bevy's full-screen triangle covers the view's viewport, so `in.uv` spans the viewport.
@fragment
fn fragment(in: FullscreenVertexOutput) -> @location(0) vec2<f32> {
    let pixel = vec2<i32>(in.position.xy);
    let scene = textureLoad(scene_depth, pixel, 0);
    let entity = textureLoad(entity_depth, pixel, 0);
    // The prepass drew the nearest surface here and wrote its motion already.
    if entity != 0.0 && abs(scene - entity) <= 1e-6 * scene {
        discard;
    }
    // Homogeneous clip position: at the sky's zero depth it maps to a direction (w = 0), which
    // reprojects by the camera's turn alone.
    let clip = vec4((in.uv * 2.0 - 1.0) * vec2(1.0, -1.0), scene, 1.0);
    let current = reprojection.current_from_clip * clip;
    let previous = reprojection.previous_from_clip * clip;
    return screen_motion(current, previous);
}
