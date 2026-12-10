// Multiplies the opaque scene by its screen-space occlusion, through the pass's blend state,
// upsampling the half-resolution occlusion from the texels nearest each pixel whose depth
// matches the pixel's: 2×2 texels under temporal anti-aliasing, whose noise turns every
// frame; otherwise 4×4, which also averages the fixed 4×4 noise pattern.
import bevy_core_pipeline::fullscreen_vertex_shader::FullscreenVertexOutput;
import bevy_pbr::prepass::utils::prepass_depth;
import bevy_pbr::render::view_transformations::depth_ndc_to_view_z;

// Half resolution: occlusion in red, the linear view depth it was taken at in green.
@group(1) @binding(0) var occlusion: texture_2d<f32>;

// Relative depth difference over which a texel's weight falls to zero.
const DEPTH_TOLERANCE: f32 = 0.05;

@fragment
fn fragment(in: FullscreenVertexOutput) -> @location(0) vec4<f32> {
    let depth = prepass_depth(in.position, 0u);
    if depth <= 0.0 {
        return vec4(1.0);
    }
    let center = -depth_ndc_to_view_z(depth);
    // The texel at or above-left of the pixel, whose own pixel lies at twice its position.
    let base = vec2<i32>(floor((in.position.xy - 0.5) * 0.5));
    let size = vec2<i32>(textureDimensions(occlusion)) - 1;
    var first = 0;
    var last = 1;
    @if(!OCCLUSION_TEMPORAL) {
        first = -1;
        last = 2;
    }
    var sum = 0.0;
    var weights = 0.0;
    for (var y = first; y <= last; y++) {
        for (var x = first; x <= last; x++) {
            let texel = textureLoad(occlusion, clamp(base + vec2(x, y), vec2(0), size), 0);
            let weight = saturate(1.0 - abs(texel.g - center) / (DEPTH_TOLERANCE * center));
            sum += texel.r * weight;
            weights += weight;
        }
    }
    // A pixel no texel matches, along thin edges, keeps its light.
    let ao = select(1.0, sum / weights, weights > 1e-3);
    return vec4(vec3(ao), 1.0);
}
