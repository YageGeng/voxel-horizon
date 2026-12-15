// Both representations use the same coverage decision per screen sample.
// The true eye is allowed to drift around its anchor. Account for this drift
// continuously instead of permanently giving up two half-diagonals of detail.
import bevy_pbr::render::mesh_view_bindings::view;

// Interleaved ranks follow the camera sample pattern. Use the actual world
// position so neither tree crowns nor cross-column walls reveal a square edge.
fn distant_pixel(pixel: vec2<f32>, point: vec2<f32>, radius: f32) -> bool {
    if radius < 4.0 {
        return false;
    }
    let eye = view.world_position.xz;
    let end = radius * 32.0;
    let width = min(24.0, (end - 48.0) * 0.16);
    // Each component bounds the separation of the two chunk centers by the
    // triangle inequality. abs(fract - 0.5) is continuous across signed seams.
    let margin = abs(fract(eye / 32.0) - 0.5) * 32.0 + 16.0;
    let upper = length(abs(point - eye) + margin);
    let weight = smoothstep(end - width, end, upper);
    let rank = 52.9829189 * fract(dot(floor(pixel), vec2(0.06711056, 0.00583715)));
    // Use the projection shared by depth and color instead of a pass-specific
    // shader define. Non-jittered cameras keep an exactly stationary mask.
    let jitter = view.clip_from_view[2].xy * view.viewport.zw * 0.5;
    return fract(rank + jitter.x + 0.5 * jitter.y) < weight;
}
