// Light shafts, marched at half resolution: sunlight the haze and mist scatter toward the eye
// wherever the sun's cascaded shadow maps leave the air lit. RGB holds the exposed light,
// alpha the view depth of the pixel the march stands for, which the upsample weights by.
import bevy_core_pipeline::fullscreen_vertex_shader::FullscreenVertexOutput;
import bevy_pbr::prepass::utils::prepass_depth;
import bevy_pbr::render::mesh_view_bindings::{globals, lights, view};
import bevy_pbr::render::shadows::fetch_directional_shadow;
import bevy_pbr::render::utils::interleaved_gradient_noise;
import bevy_pbr::render::view_transformations::{position_ndc_to_world, uv_to_ndc};
import voxel_render::fog_layers::{TerrainFog, hg, layer_density};
import super::shaft_depth::view_depth;
import super::voxel_sun::sunlight;
@if(UNDERWATER)
import voxel_render::water_optics::{WATER_COLOR, WATER_EXTINCTION, transmission};

// Mirrors `ShaftsUniform` in voxel-render.
struct Shafts {
    steps: u32,
    water_surface: f32,
    strength: f32,
}

@group(1) @binding(0) var<storage, read> fog: TerrainFog;
@group(1) @binding(1) var<uniform> shafts: Shafts;

// Forward scattering of the shafts: softer than the sun glow, so beams read from the side.
const PHASE_G: f32 = 0.6;
// Distance standing for the sky's, past every shadow map.
const FAR_AIR: f32 = 4096.0;
// Share of the scattered sunlight the shafts add. Haze and mist already take the sky's
// color everywhere; shafts add only the sun's direct light where it gets through, and at
// full strength low sun through morning mist veils the whole view.
const SHAFT_INTENSITY: f32 = 0.3;
// Farthest water the march reaches; past it water has absorbed nearly all light.
const WATER_REACH: f32 = 48.0;
// Blocks per cycle of the surface ripples that break sunlight into beams.
const RIPPLE_SCALE: f32 = 0.35;

// Distance of sample `i` along a ray of `reach` and the stretch since the previous one.
// Samples crowd toward the eye, where shafts are sharpest; `jitter` shifts them every frame
// so temporal anti-aliasing averages the banding away.
fn step_span(i: u32, jitter: f32, reach: f32) -> vec2<f32> {
    let steps = f32(shafts.steps);
    let s = (f32(i) + jitter) / steps;
    let before = max(s - 1.0 / steps, 0.0);
    return vec2(s * s, s * s - before * before) * reach;
}

// Whether the sun reaches world `point`, 0 to 1, from its cascaded shadow maps.
fn sun_visible(point: vec3<f32>, pixel: vec2<f32>) -> f32 {
    let view_z = (view.view_from_world * vec4(point, 1.0)).z;
    return fetch_directional_shadow(0u, vec4(point, 1.0), vec3(0.0), view_z, pixel);
}

// A pseudo-random value in 0..1 for a lattice corner, from an integer hash.
fn corner_hash(corner: vec2<f32>) -> f32 {
    let c = bitcast<vec2<u32>>(vec2<i32>(corner));
    var h = (c.x * 0x9e3779b9u) ^ (c.y * 0x85ebca6bu);
    h ^= h >> 16u;
    h *= 0x7feb352du;
    h ^= h >> 15u;
    h *= 0x846ca68bu;
    h ^= h >> 16u;
    return f32(h) / 4294967295.0;
}

// Smooth value noise in 0..1 over the plane, from hashed lattice corners.
fn value_noise(p: vec2<f32>) -> f32 {
    let cell = floor(p);
    let f = p - cell;
    let u = f * f * (3.0 - 2.0 * f);
    return mix(
        mix(corner_hash(cell), corner_hash(cell + vec2(1.0, 0.0)), u.x),
        mix(corner_hash(cell + vec2(0.0, 1.0)), corner_hash(cell + vec2(1.0, 1.0)), u.x),
        u.y,
    );
}

// Sunlight the water scatters toward the eye along `dir`, up to `reach` blocks, where it is
// lit: dimmed by the water above each point and broken into beams by the rippling surface
// the sun's path crossed.
@if(UNDERWATER)
fn underwater_beams(
    eye: vec3<f32>,
    dir: vec3<f32>,
    reach: f32,
    to_sun: vec3<f32>,
    jitter: f32,
    pixel: vec2<f32>,
) -> vec3<f32> {
    // Blocks of slanted sun path per block of depth; a low sun crosses more water.
    let slant = 1.0 / max(to_sun.y, 0.1);
    let drift = globals.time * vec2(0.3, 0.2);
    var scattered = 0.0;
    var through = 1.0;
    for (var i = 0u; i < shafts.steps; i++) {
        let span = step_span(i, jitter, reach);
        let point = eye + dir * span.x;
        let below = max(shafts.water_surface - point.y, 0.0);
        let crossing = (point.xz + to_sun.xz * (below * slant)) * RIPPLE_SCALE;
        let ripples = value_noise(crossing + drift) * value_noise(crossing * 2.3 - drift.yx);
        let beam = smoothstep(0.15, 0.45, ripples);
        through *= transmission(span.y);
        scattered += through * WATER_EXTINCTION * span.y * sun_visible(point, pixel)
            * transmission(below * slant) * beam;
    }
    let phase = hg(dot(dir, to_sun), PHASE_G);
    // Water tints what it scatters like its own color, normalized to its blue.
    return sunlight(eye) * WATER_COLOR / WATER_COLOR.b * (view.exposure * scattered * phase);
}

@fragment
fn fragment(in: FullscreenVertexOutput) -> @location(0) vec4<f32> {
    // The full-resolution pixel this half-resolution one stands for.
    let full = vec4(floor(in.position.xy) * 2.0 + 0.5, 0.0, 1.0);
    let depth = prepass_depth(full, 0u);
    let ndc = uv_to_ndc(in.uv);
    let eye = view.world_position;
    let stored_depth = view_depth(depth);
    // Reverse Z: the near plane is at depth 1, the sky at depth 0.
    let dir = normalize(position_ndc_to_world(vec3(ndc, 1.0)) - eye);
    // ponytail: blended water writes no depth, so a dry ray runs on to the bed and marches
    // the water below the surface as air; end rays at the water surface once water writes
    // depth (water step).
    var surface = FAR_AIR;
    if depth > 0.0 {
        surface = length(position_ndc_to_world(vec3(ndc, depth)) - eye);
    }
    if lights.n_directional_lights == 0u {
        return vec4(0.0, 0.0, 0.0, stored_depth);
    }
    let light = &lights.directional_lights[0];
    let reach = min(surface, (*light).cascades[(*light).num_cascades - 1u].far_bound);
    let jitter = interleaved_gradient_noise(in.position.xy, globals.frame_count);
    @if(UNDERWATER) {
        // For the same reason a ray rising toward the surface ends where it leaves the water,
        // instead of marching on through the air above as lit water.
        var water_reach = min(reach, WATER_REACH);
        if dir.y > 0.0 {
            water_reach = min(water_reach, max(shafts.water_surface - eye.y, 0.0) / dir.y);
        }
        let beams = underwater_beams(eye, dir, water_reach, (*light).direction_to_light, jitter, full.xy);
        return vec4(beams, stored_depth);
    }
    var scattered = 0.0;
    var through = 1.0;
    for (var i = 0u; i < shafts.steps; i++) {
        let span = step_span(i, jitter, reach);
        let point = eye + dir * span.x;
        let density = layer_density(fog.haze, point.y) + layer_density(fog.mist, point.y);
        scattered += through * density * span.y * sun_visible(point, full.xy);
        through *= exp(-density * span.y);
    }
    // Weaker toward noon and stronger near the horizon, like Complementary's shafts.
    let horizon = 1.0 + (1.0 - abs(dir.y)) * (1.0 - abs(dir.y));
    let phase = hg(dot(dir, (*light).direction_to_light), PHASE_G);
    let rgb = sunlight(eye) * (view.exposure * scattered * phase * shafts.strength * horizon * SHAFT_INTENSITY);
    return vec4(rgb, stored_depth);
}
