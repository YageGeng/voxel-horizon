// Water surfaces seen from the air. The water between the surface and the bed behind it
// absorbs and scatters light as it does around a submerged eye; the opaque scene's depth,
// copied into the depth prepass texture, locates the bed. On top, the surface mirrors the sky
// by Fresnel's law and glints in the sun.
//
// Two paths. Blending: a few crossing sine waves ripple the surface and standard blending
// lets the bed's light through. Optics, in views with a copy of the opaque scene
// (`VIEW_TRANSMISSION_TEXTURE`) and on upward faces only: the ripple normal map ripples the
// surface, which refracts the bed it reads from the copy and covers what lies behind it.
import bevy_pbr::render::mesh_view_bindings::{globals, lights, view};
import bevy_render::maths::PI;
import super::voxel_sun::{sun_visible, sunlight};
import super::water_reflection::{mirror_direction, sky_reflection, water_reflection};
import super::water_refraction::WaterBed;
import voxel_render::water_optics::{sky_light, current_transmission, water_scatter, water_tint};
@if(VIEW_TRANSMISSION_TEXTURE)
import bevy_pbr::render::mesh_view_bindings::{view_transmission_sampler, view_transmission_texture};
// Moving sheets also carry the ripple map in views without a scene copy.
import voxel_render::water_optics::{water_normal, water_normal_sampler};
@if(VIEW_TRANSMISSION_TEXTURE)
import voxel_render::water_normals::water_ripples;
@if(VIEW_TRANSMISSION_TEXTURE)
import super::water_refraction::refracted_bed;
@if(VOXEL_WATER_CAUSTICS && VIEW_TRANSMISSION_TEXTURE)
import super::water_caustics::caustic_light;

// Reflectance of water seen head-on.
const WATER_F0: f32 = 0.02;
// Both endpoints use perceptual roughness. Preserve the quiet-water GGX slope of 0.02.
const GLINT_ROUGHNESS: f32 = sqrt(0.02);
// A turbulent surface spreads the solar disk over a much wider range of slopes.
const FLOW_ROUGHNESS: f32 = 0.84;
// Fraction of grazing reflection lost in a moving sheet, independent of glint width.
const FLOW_MIRROR_LOSS: f32 = 0.70;
// Crossing waves as (direction x, direction z, wavelength in blocks, peak slope). The longest
// three, which outlast the rest in the distance, run three ways so they never line up into
// stripes.
const WAVES = array<vec4<f32>, 6>(
    vec4(0.799, 0.602, 6.1, 0.030),
    vec4(-0.530, 0.848, 5.3, 0.030),
    vec4(0.940, -0.342, 4.6, 0.030),
    vec4(0.174, 0.985, 2.9, 0.025),
    vec4(-0.940, 0.342, 2.1, 0.020),
    vec4(0.500, -0.866, 1.4, 0.015),
);

// Fixed east/west and north/south projections, each including the vertical
// fall. Blend their samples, never rotated world coordinates: a changing
// direction would otherwise move the texture phase farther from the origin.
fn strip_uv(p: vec3<f32>, axes: vec2<f32>) -> vec4<f32> {
    return 0.5 * vec4(-axes.x * p.z, axes.x * p.x - p.y, axes.y * p.x, axes.y * p.z - p.y);
}

// Both projections use the existing strip's frame and world gradients. The
// vanishing weight of a reversing axis hides its change of orientation.
fn stream_color(
    strip: texture_2d_array<f32>,
    strip_sampler: sampler,
    layer: i32,
    position: vec3<f32>,
    velocity: vec2<f32>,
    dx: vec3<f32>,
    dy: vec3<f32>,
) -> vec4<f32> {
    let axes = select(vec2(-1.0), vec2(1.0), velocity >= vec2(0.0));
    let uv = strip_uv(position, axes);
    let grad_x = strip_uv(dx, axes);
    let grad_y = strip_uv(dy, axes);
    let weights = velocity * velocity;
    let along_z = weights.y / max(weights.x + weights.y, 1e-6);
    // Axis-aligned sheets dominate most streams. Their weaker projection
    // contributes less than two percent, including the zero-velocity fallback.
    if along_z > 0.98 {
        return textureSampleGrad(strip, strip_sampler, uv.zw, layer, grad_x.zw, grad_y.zw);
    }
    let x = textureSampleGrad(strip, strip_sampler, uv.xy, layer, grad_x.xy, grad_y.xy);
    if along_z < 0.02 {
        return x;
    }
    let z = textureSampleGrad(strip, strip_sampler, uv.zw, layer, grad_x.zw, grad_y.zw);
    return mix(x, z, along_z);
}

// Perturb a moving surface in its own tangent plane. The sprite already scrolls down V
// over one animation cycle, so only the static normal map needs the matching translation.
fn current_normal(uv: vec2<f32>, normal: vec3<f32>, downstream: vec3<f32>, footprint: f32) -> vec3<f32> {
    let texels = footprint * f32(textureDimensions(water_normal).x);
    let fade = 1.0 - smoothstep(0.75, 2.0, texels);
    let slope = (textureSampleLevel(water_normal, water_normal_sampler, uv, 0.0).rg * 2.0 - 1.0) * (0.16 * fade);
    return normalize(normal + cross(normal, downstream) * slope.x + downstream * slope.y);
}

// Normal of rippled water at `position` whose face has the flat normal `normal`, where one
// pixel spans `footprint` blocks of the surface. Only upward faces ripple. Each wave travels
// at the speed deep water carries waves of its length, taking blocks as metres, and fades out
// as it narrows to a few pixels, so distant water does not shimmer.
fn wave_normal(position: vec3<f32>, normal: vec3<f32>, footprint: f32) -> vec3<f32> {
    if normal.y < 0.5 {
        return normal;
    }
    var waves = WAVES;
    var slope = vec2(0.0);
    for (var i = 0u; i < 6u; i++) {
        let wave = waves[i];
        let k = 2.0 * PI / wave.z;
        let phase = k * dot(wave.xy, position.xz) - sqrt(9.8 * k) * globals.time;
        let fade = saturate(wave.z / (2.0 * footprint) - 1.0);
        slope += wave.xy * (wave.w * fade * cos(phase));
    }
    return normalize(vec3(-slope.x, 1.0, -slope.y));
}

// Exposed sunlight the rippled surface with normal `rippled` mirrors toward the eye along
// `eye`, unless something shades the water at `position`, whose face normal is `normal`.
fn sun_glint(position: vec3<f32>, normal: vec3<f32>, rippled: vec3<f32>, eye: vec3<f32>, flow: f32) -> vec3<f32> {
    if lights.n_directional_lights == 0u {
        return vec3(0.0);
    }
    let light = &lights.directional_lights[0];
    let to_light = (*light).direction_to_light;
    let half_way = normalize(to_light + eye);
    let n_dot_h = saturate(dot(rippled, half_way));
    let l_dot_h = saturate(dot(to_light, half_way));
    // Interpolate like units across the landing before converting to GGX slope.
    let roughness = mix(GLINT_ROUGHNESS, FLOW_ROUGHNESS, flow);
    let slope = roughness * roughness;
    let a2 = slope * slope;
    let lobe = n_dot_h * n_dot_h * (a2 - 1.0) + 1.0;
    let fresnel = WATER_F0 + (1.0 - WATER_F0) * pow(1.0 - l_dot_h, 5.0);
    // GGX distribution with Kelemen's visibility term.
    var glint = a2 / (PI * lobe * lobe) * fresnel * saturate(dot(rippled, to_light))
        / (4.0 * max(l_dot_h * l_dot_h, 1e-4));
    // Shadows are only worth sampling where the glint shows.
    if glint > 1e-3 {
        glint *= sun_visible(position, normal);
    }
    // Bubbles break the mirror on a rapid. Leave a broad moving sheen
    // without concentrating the full disk into the sharp bend at the crest.
    return sunlight(position) * glint * (1.0 - 0.68 * flow) * view.exposure;
}

// What `water_above` hands back. `surface` is the reflected sky and sun over the lit texture
// over the water body, in straight alpha. On the blending path the bed's light comes through
// standard blending and `bed` is zero. On the optics path (`opaque`) the surface reads the
// bed itself: `bed` is the bed light crossing the water, already fogged by the opaque pass
// that drew it, and the fragment covers what lies behind it once the caller has fogged
// `surface` and added `bed`.
struct WaterShade {
    surface: vec4<f32>,
    bed: vec3<f32>,
    opaque: bool,
}

// What the eye sees at the front side of a water face at `position` with face normal
// `normal`: reflected sky and sun over the lit texture `color` over the water body over the
// bed behind it. `sky_level` and `lamp` are the face's light levels (0..1),
// `exposure_scale` the terrain's relative exposure, `foam` (0..1) how much shore foam
// covers the face, which hides the reflection, and `below` the bed straight behind it.
// `current` holds the moving normal and its weight, which falls to zero at a still pool.
fn water_above(
    color: vec4<f32>,
    frag_coord: vec4<f32>,
    position: vec3<f32>,
    normal: vec3<f32>,
    sky_level: f32,
    lamp: f32,
    exposure_scale: f32,
    foam: f32,
    below: WaterBed,
    current: vec4<f32>,
    wall: bool,
) -> WaterShade {
    let to_eye = view.world_position - position;
    let distance = length(to_eye);
    let eye = to_eye / distance;
    // A pixel's angular size, stretched along the surface as the view grazes it.
    let pixel = 2.0 / (view.clip_from_view[1][1] * view.viewport.w);
    let footprint = distance * pixel / max(abs(dot(eye, normal)), 0.01);
    // The current normal blends into the pool's wind waves across the landing.
    var rippled = current.xyz;
    // Share of the bed's light that crosses the water to the surface.
    var through: f32;
    var bed = vec3(0.0);
    var opaque = false;
    @if(VIEW_TRANSMISSION_TEXTURE && DEPTH_PREPASS) {
        // Keep a sheet on a single composition path through its curved ends.
        if !wall && (normal.y > 0.5 || current.w > 0.0) {
            opaque = true;
            if current.w < 1.0 {
                let still = water_ripples(water_normal, water_normal_sampler, position, normal, footprint, globals.time, sky_light.air);
                rippled = normalize(mix(still, rippled, current.w));
            }
            let refracted = refracted_bed(frag_coord, position, rippled, normal, distance, below);
            // Use the refracted ray for both absorption and entrained-air scattering.
            through = current_transmission(refracted.bed.path, current.w);
            bed = textureSampleLevel(view_transmission_texture, view_transmission_sampler, refracted.uv, 0.0).rgb;
            // Sunlight this surface focuses onto the bed below it.
            @if(VOXEL_WATER_CAUSTICS) {
                bed *= 1.0 + caustic_light(water_normal, water_normal_sampler, refracted.bed.point, position.y);
            }
        }
    }
    if !opaque {
        if current.w < 1.0 {
            rippled = normalize(mix(wave_normal(position, normal, footprint), rippled, current.w));
        }
        // Vertical sheets and cameras without refraction share the same optical law.
        through = current_transmission(below.path, current.w);
    }
    // Rough flowing sheets keep less of the mirror term at grazing angles.
    let grazing = 1.0 - current.w * FLOW_MIRROR_LOSS;
    let fresnel = WATER_F0 + (grazing - WATER_F0) * pow(1.0 - saturate(dot(rippled, eye)), 5.0);
    let direction = mirror_direction(eye, rippled);
    // The sky, or on the optics path terrain on screen as well; foam hides it.
    var reflection = sky_reflection(direction, sky_level);
    if opaque {
        reflection = water_reflection(position, rippled, direction, frag_coord, distance, reflection);
    }
    // A breaker obscures the specular lobe as well as the reflected scene.
    // Preserve the quiet shore's original solar glint.
    let shine = reflection * fresnel * (1.0 - foam)
        + sun_glint(position, normal, rippled, eye, current.w) * (1.0 - foam * current.w);
    // Light entering the surface past the reflection and the texture.
    let entering = (1.0 - fresnel) * (1.0 - color.a);
    let alpha = 1.0 - entering * through;
    let rgb = shine + (1.0 - fresnel) * color.a * color.rgb
        // Scattering is computed at EV 13; the reflected sky and the glint already carry
        // view.exposure.
        + entering * (1.0 - through) * water_scatter(water_tint(position.xz), sky_level, lamp)
            * exposure_scale;
    // The bed's light crossing the water: what blending would let through, 1 - alpha of it.
    return WaterShade(vec4(rgb / max(alpha, 1e-4), alpha), bed * (entering * through), opaque);
}
