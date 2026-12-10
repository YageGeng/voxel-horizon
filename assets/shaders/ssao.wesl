// Screen-space ambient occlusion after Complementary Reimagined's, at half resolution: each
// texel stands for the frame pixel at twice its position. Around that pixel, pairs
// of depth samples on opposite sides compare their linear depth with the pixel's. A plane
// balances each pair's nearer and farther sample, so only creases darken; a sample far in
// front of the pixel counts as open again, so silhouettes do not darken what lies behind
// them. Group 0 is Bevy's mesh view bind group, for the prepass depth that the water bed
// copy completed with the whole opaque scene.
import bevy_core_pipeline::fullscreen_vertex_shader::FullscreenVertexOutput;
import bevy_pbr::prepass::utils::prepass_depth;
import bevy_pbr::render::mesh_view_bindings::{globals, view};
import bevy_pbr::render::view_transformations::{depth_ndc_to_view_z, frag_coord_to_ndc, position_ndc_to_world};
import bevy_render::maths::PI;
import voxel_render::fog_layers::{TerrainFog, border_fade, height_optical_depth};

@group(1) @binding(0) var<storage, read> fog: TerrainFog;

// Sample pairs per pixel and the sampling radius relative to the screen, from the quality
// the pipeline was specialized for.
const ITERATIONS: u32 = constants::OCCLUSION_ITERATIONS;
const SCALE: f32 = f32(constants::OCCLUSION_SCALE_MILLI) / 1000.0;

// Nearest view depth, in blocks, of the world: the player's half width keeps every block
// face farther, so only the hand and what it holds come closer, and those stay unoccluded.
const NEAREST: f32 = 0.3;
// Complementary's default strength, the exponent of the averaged occlusion.
const STRENGTH: f32 = 0.4;
// Linear depth samples take where the sky shows: far behind everything, and within the
// half floats the texture stores it in.
const SKY_DEPTH: f32 = 6e4;
// Rotates the temporal noise by the golden ratio each frame, as Complementary does.
const GOLDEN_RATIO: f32 = 0.618034;

// Linear view depth in blocks of the opaque scene at frame pixel `pixel`, clamped into the
// view, or `SKY_DEPTH` where the sky shows (depth 0 under reverse Z).
fn linear_depth(pixel: vec2<f32>) -> f32 {
    let inside = clamp(pixel, view.viewport.xy, view.viewport.xy + view.viewport.zw - 1.0);
    let depth = prepass_depth(vec4(inside, 0.0, 1.0), 0u);
    if depth <= 0.0 {
        return SKY_DEPTH;
    }
    return -depth_ndc_to_view_z(depth);
}

// The rotation noise (0..1) at half-resolution texel `pixel`: interleaved gradient noise
// turning every frame under temporal anti-aliasing, which averages it; otherwise a fixed
// 4×4 ordered pattern, which the apply pass's 4×4 blur averages exactly.
fn noise(pixel: vec2<f32>) -> f32 {
    @if(OCCLUSION_TEMPORAL) {
        let ign = fract(52.9829189 * fract(dot(floor(pixel), vec2(0.06711056, 0.00583715))));
        return fract(ign + GOLDEN_RATIO * f32(globals.frame_count % 3600u));
    }
    @else {
        let cell = vec2<u32>(floor(pixel)) % 4u;
        // 4×4 Bayer matrix, rows packed into nibbles.
        let rows = array<u32, 4>(0x8020u, 0x4c6eu, 0xa082u, 0x6e4cu);
        let bayer = (rows[cell.y] >> (cell.x * 4u)) & 15u;
        return (f32(bayer) + 0.5) / 16.0;
    }
}

// Share (0..1) of the fogs over the surface at world `point` that the eye sees through:
// haze and mist, and the border fade.
fn fog_clearance(point: vec3<f32>) -> f32 {
    let ray = point - view.world_position;
    let depth = height_optical_depth(fog.haze, view.world_position, ray)
        + height_optical_depth(fog.mist, view.world_position, ray);
    return exp(-depth) * (1.0 - border_fade(fog, length(ray.xz)));
}

// Occlusion in red and the linear view depth the upsample weights by in green.
@fragment
fn fragment(in: FullscreenVertexOutput) -> @location(0) vec4<f32> {
    // The frame pixel this half-resolution texel stands for.
    let pixel = vec4(floor(in.position.xy) * 2.0 + 0.5, 0.0, 1.0);
    let depth = prepass_depth(pixel, 0u);
    if depth <= 0.0 {
        return vec4(1.0, SKY_DEPTH, 0.0, 1.0);
    }
    let center = -depth_ndc_to_view_z(depth);
    if center < NEAREST {
        return vec4(1.0, center, 0.0, 1.0);
    }
    // Complementary's radius in screen units, scale × fov / max(depth, 3), taken to pixels:
    // about 2 × scale blocks of the surface beyond three blocks.
    let reach = SCALE * view.clip_from_view[1][1] * view.viewport.w / max(center, 3.0);
    let dither = noise(in.position.xy);
    var ao = 0.0;
    for (var i = 1u; i <= ITERATIONS; i++) {
        let x = f32(i) + dither;
        let turn = fract(x * 1.414) * PI;
        let along = vec2(cos(turn), sin(turn)) * x / f32(ITERATIONS);
        var offset = along * along * reach;
        if i % 2u == 0u {
            offset.y = -offset.y;
        }
        // Twice the depth by which each sample stands in front of the pixel.
        let a = 2.0 * (center - linear_depth(pixel.xy + offset));
        let b = 2.0 * (center - linear_depth(pixel.xy - offset));
        let open = saturate(0.5 - a) + saturate(0.5 - b);
        let beyond = saturate(0.5 * a - 1.0) + saturate(0.5 * b - 1.0);
        ao += saturate(open + beyond);
    }
    ao = pow(ao / f32(ITERATIONS), STRENGTH);
    // Fog already covers the scene, so it covers the occlusion as much.
    let point = position_ndc_to_world(vec3(frag_coord_to_ndc(pixel).xy, depth));
    return vec4(mix(1.0, ao, fog_clearance(point)), center, 0.0, 1.0);
}
