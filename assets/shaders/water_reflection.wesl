// What a rippled water surface mirrors: the sky, and in views with a scene color copy the
// terrain on screen, found by marching the mirrored ray through the opaque scene's depth
// like Complementary's reflections. Hits fade near the screen's edges and at long range,
// and misses fall back to the sky, so terrain off screen or hidden from the eye mirrors as
// sky.
import bevy_pbr::render::mesh_view_bindings::{view, lights};
import voxel_render::weather_sky::cloud_layer;
import voxel_render::cell_light::relative_exposure;
import super::voxel_fog::sky_color;
@if(VOXEL_WATER_SSR && VIEW_TRANSMISSION_TEXTURE && DEPTH_PREPASS)
import bevy_pbr::prepass::utils::prepass_depth;
@if(VOXEL_WATER_SSR && VIEW_TRANSMISSION_TEXTURE && DEPTH_PREPASS)
import bevy_pbr::render::mesh_view_bindings::{globals, view_transmission_sampler, view_transmission_texture};
@if(VOXEL_WATER_SSR && VIEW_TRANSMISSION_TEXTURE && DEPTH_PREPASS)
import bevy_pbr::render::utils::interleaved_gradient_noise;
@if(VOXEL_WATER_SSR && VIEW_TRANSMISSION_TEXTURE && DEPTH_PREPASS)
import super::shaft_depth::view_depth;

// Farthest a reflected ray is marched, in blocks; hits fade out before it.
const REACH: f32 = 96.0;
// Lift of the march's start off the surface, in blocks, and its growth per block of
// distance, where depth is coarser.
const LIFT: f32 = 0.05;
const LIFT_PER_BLOCK: f32 = 0.02;
// Thickness, in blocks, a scene surface is taken to have behind its depth, as a share of the
// step that crossed it plus a fixed margin: a ray farther behind passed under the surface.
const THICKNESS_PER_STEP: f32 = 1.5;
const THICKNESS: f32 = 0.5;
// Depth error, in blocks, left after refinement beyond which a hit is a thin edge the ray
// slipped past.
const MAX_RESIDUAL: f32 = 1.0;
// Bisections that refine a hit inside its step.
const REFINEMENTS: u32 = 6u;
// Share of the screen, at each edge, over which hits fade into the sky.
const EDGE_FADE: f32 = 0.1;
// Ray length, in blocks, after which hits fade, and over which they fade out.
const FAR_FADE_START: f32 = 72.0;
const FAR_FADE_LENGTH: f32 = REACH - FAR_FADE_START;

// A point of the march: its pixel in the scene copy and how far, in blocks along the view
// axis, it lies behind the scene surface there; negative in front.
struct MarchPoint {
    pixel: vec2<f32>,
    behind: f32,
    inside: bool,
}

// The march point `t` blocks along the view-space ray from `origin` in direction `dir`.
@if(VOXEL_WATER_SSR && VIEW_TRANSMISSION_TEXTURE && DEPTH_PREPASS)
fn march_point(origin: vec3<f32>, dir: vec3<f32>, t: f32) -> MarchPoint {
    let point = origin + dir * t;
    let clip = view.clip_from_view * vec4(point, 1.0);
    let uv = clip.xy / clip.w * vec2(0.5, -0.5) + 0.5;
    let pixel = uv * view.viewport.zw + view.viewport.xy;
    if clip.w <= 0.0 || any(uv < vec2(0.0)) || any(uv > vec2(1.0)) {
        return MarchPoint(pixel, 0.0, false);
    }
    let scene = view_depth(prepass_depth(vec4(pixel, 0.0, 0.0), 0u));
    return MarchPoint(pixel, -point.z - scene, true);
}

// Terrain on screen the ray from `position`, `distance` from the eye, along `mirrored`
// reaches, as (color, confidence), or zero confidence for a miss. `rippled` lifts the start
// off the surface.
@if(VOXEL_WATER_SSR && VIEW_TRANSMISSION_TEXTURE && DEPTH_PREPASS)
fn march(position: vec3<f32>, rippled: vec3<f32>, mirrored: vec3<f32>, frag_coord: vec4<f32>, distance: f32) -> vec4<f32> {
    let start = position + rippled * (LIFT + LIFT_PER_BLOCK * distance);
    let origin = (view.view_from_world * vec4(start, 1.0)).xyz;
    // The view transform is rigid, so the unit direction stays unit length.
    let dir = (view.view_from_world * vec4(mirrored, 0.0)).xyz;
    // Rays toward the eye leave the depth buffer behind them.
    if dir.z > 0.0 {
        return vec4(0.0);
    }
    // Samples spread quadratically over the whole reach, dense near the surface where
    // reflections are sharpest, so every step the options pay for is used. The jitter shifts
    // them per pixel, and per frame only where temporal anti-aliasing blends the frames.
    var frame = 0u;
    @if(TEMPORAL_JITTER) {
        frame = globals.frame_count;
    }
    let jitter = interleaved_gradient_noise(frag_coord.xy, frame);
    let steps = f32(constants::VOXEL_WATER_SSR_STEPS);
    var reached = 0.0;
    for (var i = 0u; i < constants::VOXEL_WATER_SSR_STEPS; i++) {
        let share = (f32(i) + jitter) / steps;
        let next = REACH * share * share;
        let step = next - reached;
        let point = march_point(origin, dir, next);
        if !point.inside {
            break;
        }
        // Behind the surface, but by less than the step could skip: not passing under it.
        if point.behind > 0.0 && point.behind < step * THICKNESS_PER_STEP + THICKNESS {
            var near = reached;
            var far = next;
            var hit = point;
            for (var j = 0u; j < REFINEMENTS; j++) {
                let middle = 0.5 * (near + far);
                let probe = march_point(origin, dir, middle);
                if probe.inside && probe.behind > 0.0 {
                    far = middle;
                    hit = probe;
                } else {
                    near = middle;
                }
            }
            if hit.behind > MAX_RESIDUAL {
                return vec4(0.0);
            }
            let size = vec2<f32>(textureDimensions(view_transmission_texture));
            let uv = (hit.pixel - view.viewport.xy) / view.viewport.zw;
            let edge = min(min(uv.x, 1.0 - uv.x), min(uv.y, 1.0 - uv.y));
            let confidence = smoothstep(0.0, EDGE_FADE, edge)
                * saturate(1.0 - (far - FAR_FADE_START) / FAR_FADE_LENGTH);
            let color = textureSampleLevel(view_transmission_texture, view_transmission_sampler, hit.pixel / size, 0.0).rgb;
            return vec4(color, confidence);
        }
        reached = next;
    }
    return vec4(0.0);
}

// Direction the rippled surface with normal `rippled` mirrors the eye's view along `eye`
// (both unit length, the eye's direction from the surface), folded back above the horizon
// where ripples tip a grazing reflection below it.
fn mirror_direction(eye: vec3<f32>, rippled: vec3<f32>) -> vec3<f32> {
    var direction = reflect(-eye, rippled);
    direction.y = abs(direction.y);
    return direction;
}

// Sky the surface mirrors along `direction`, before Fresnel. Covered water, of sky light
// `sky_light` (0..1), reflects less sky, as it scatters less skylight.
fn sky_reflection(direction: vec3<f32>, sky_light: f32) -> vec3<f32> {
    var sky = sky_color(direction).rgb;
    if lights.n_directional_lights > 0u {
        // The real view already integrates the foreground rain. Mirror only the cloud deck.
        let clouds = cloud_layer(normalize(direction), lights.directional_lights[0].direction_to_light, 2u, 0.0, 0.0);
        sky = mix(sky, clouds.rgb * relative_exposure(view.exposure), clouds.a);
    }
    return sky * (sky_light * sky_light);
}

// What the rippled surface at `position`, `distance` from the eye, with rippled normal
// `rippled`, mirrors along `direction`, before Fresnel: `sky`, or terrain on screen where
// the march finds it.
fn water_reflection(
    position: vec3<f32>,
    rippled: vec3<f32>,
    direction: vec3<f32>,
    frag_coord: vec4<f32>,
    distance: f32,
    sky: vec3<f32>,
) -> vec3<f32> {
    var reflection = sky;
    @if(VOXEL_WATER_SSR && VIEW_TRANSMISSION_TEXTURE && DEPTH_PREPASS) {
        let terrain = march(position, rippled, direction, frag_coord, distance);
        reflection = mix(sky, terrain.rgb, terrain.a);
    }
    return reflection;
}
