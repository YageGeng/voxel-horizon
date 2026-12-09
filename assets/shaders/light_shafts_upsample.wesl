// Adds the half-resolution light shafts to the view, weighting the four nearest half pixels
// by how close their view depth is to this pixel's, so shafts stay off surfaces in front of
// or behind the air they lit.
import bevy_core_pipeline::fullscreen_vertex_shader::FullscreenVertexOutput;
import bevy_pbr::prepass::utils::prepass_depth;
import super::shaft_depth::view_depth;

@group(1) @binding(0) var shafts: texture_2d<f32>;

// How sharply a depth difference, relative to this pixel's depth, rejects a half pixel.
const DEPTH_SHARPNESS: f32 = 16.0;

@fragment
fn fragment(in: FullscreenVertexOutput) -> @location(0) vec4<f32> {
    let depth = view_depth(prepass_depth(in.position, 0u));
    let rejection = DEPTH_SHARPNESS / max(depth, 1.0);
    let last = vec2<i32>(textureDimensions(shafts)) - 1;
    // Half-resolution coordinates of this pixel's center and its bilinear neighbors.
    let half_pos = in.position.xy * 0.5 - 0.5;
    let base = vec2<i32>(floor(half_pos));
    let blend = half_pos - floor(half_pos);
    var light = vec3(0.0);
    var total = 0.0;
    for (var y = 0; y < 2; y++) {
        for (var x = 0; x < 2; x++) {
            let sample = textureLoad(shafts, clamp(base + vec2(x, y), vec2(0), last), 0);
            let bilinear = mix(1.0 - blend.x, blend.x, f32(x)) * mix(1.0 - blend.y, blend.y, f32(y));
            let weight = bilinear * exp(-abs(sample.a - depth) * rejection) + 1e-4;
            light += sample.rgb * weight;
            total += weight;
        }
    }
    return vec4(light / total, 0.0);
}
