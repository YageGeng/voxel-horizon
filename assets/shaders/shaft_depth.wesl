// The view depth the light shaft passes agree on: the march stores it beside the light it
// scattered, and the upsample weights half-resolution samples by it.
import bevy_pbr::render::view_transformations::depth_ndc_to_view_z;

// View depth standing for the sky, which the upsample treats as one far surface.
const SKY_DEPTH: f32 = 10000.0;

// Distance along the view axis of a pixel with reverse-Z prepass `depth`; the sky at depth
// 0 gets `SKY_DEPTH`.
fn view_depth(depth: f32) -> f32 {
    if depth > 0.0 {
        return -depth_ndc_to_view_z(depth);
    }
    return SKY_DEPTH;
}
