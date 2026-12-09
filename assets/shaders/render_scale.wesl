// Scales the world's smaller frame up to the target with a Catmull-Rom filter, sharper than
// bilinear, from five bilinear taps: each axis's four weights merge into three taps, and the
// four corner taps, whose weights are tiny, are dropped and the rest renormalized.
import bevy_sprite_render::mesh2d::vertex_output::VertexOutput;

@group(constants::MATERIAL_BIND_GROUP) @binding(0) var frame: texture_2d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(1) var frame_sampler: sampler;

// The frame's bilinear color at `uv`.
fn tap(uv: vec2<f32>) -> vec3<f32> {
    return textureSampleLevel(frame, frame_sampler, uv, 0.0).rgb;
}

@fragment
fn fragment(mesh: VertexOutput) -> @location(0) vec4<f32> {
    let size = vec2<f32>(textureDimensions(frame));
    // Mesh UVs run top-down like texture coordinates.
    let position = mesh.uv * size;
    let center = floor(position - 0.5) + 0.5;
    let f = position - center;
    // Catmull-Rom weights of the four texels around the sample, per axis.
    let w0 = f * (-0.5 + f * (1.0 - 0.5 * f));
    let w1 = 1.0 + f * f * (-2.5 + 1.5 * f);
    let w2 = f * (0.5 + f * (2.0 - 1.5 * f));
    let w3 = f * f * (-0.5 + 0.5 * f);
    // The middle two texels share one bilinear tap placed between them by their weights.
    let w12 = w1 + w2;
    let tap0 = (center - 1.0) / size;
    let tap12 = (center + w2 / w12) / size;
    let tap3 = (center + 2.0) / size;
    let color = tap(vec2(tap12.x, tap0.y)) * (w12.x * w0.y)
        + tap(vec2(tap0.x, tap12.y)) * (w0.x * w12.y)
        + tap(vec2(tap12.x, tap12.y)) * (w12.x * w12.y)
        + tap(vec2(tap3.x, tap12.y)) * (w3.x * w12.y)
        + tap(vec2(tap12.x, tap3.y)) * (w12.x * w3.y);
    let weight = w12.x * w0.y + w0.x * w12.y + w12.x * w12.y + w3.x * w12.y + w12.x * w3.y;
    // Catmull-Rom overshoots near edges; keep the result displayable.
    return vec4(max(color / weight, vec3(0.0)), 1.0);
}
