// Water surfaces seen from the air. The water between the surface and the bed behind it
// absorbs and scatters light as it does around a submerged eye; the opaque scene's depth,
// copied into the depth prepass texture, locates the bed. On top, the surface mirrors the sky
// by Fresnel's law and glints in the sun, both rippled by a few crossing waves.
@if(DEPTH_PREPASS)
import bevy_pbr::prepass::utils::prepass_depth;
import bevy_pbr::render::mesh_view_bindings::{globals, lights, view};
import bevy_pbr::render::mesh_view_types::DIRECTIONAL_LIGHT_FLAGS_SHADOWS_ENABLED_BIT;
import bevy_pbr::render::shadows::fetch_directional_shadow;
import bevy_pbr::render::view_transformations::{frag_coord_to_ndc, position_ndc_to_world};
import bevy_render::maths::PI;
import super::voxel_fog::sky_color;
import super::voxel_sun::sunlight;
import voxel_render::water_optics::{transmission, water_scatter, water_tint};

// Reflectance of water seen head-on.
const WATER_F0: f32 = 0.02;
// GGX roughness that spreads the sun's mirror image on rippled water into a glint.
const GLINT_ROUGHNESS: f32 = 0.02;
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
// Distance assumed for water whose bed lies past the loaded world.
const BOTTOMLESS: f32 = 1e4;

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
fn sun_glint(position: vec3<f32>, normal: vec3<f32>, rippled: vec3<f32>, eye: vec3<f32>, frag_coord: vec4<f32>) -> vec3<f32> {
    if lights.n_directional_lights == 0u {
        return vec3(0.0);
    }
    let light = &lights.directional_lights[0];
    let to_light = (*light).direction_to_light;
    let half_way = normalize(to_light + eye);
    let n_dot_h = saturate(dot(rippled, half_way));
    let l_dot_h = saturate(dot(to_light, half_way));
    let a2 = GLINT_ROUGHNESS * GLINT_ROUGHNESS;
    let lobe = n_dot_h * n_dot_h * (a2 - 1.0) + 1.0;
    let fresnel = WATER_F0 + (1.0 - WATER_F0) * pow(1.0 - l_dot_h, 5.0);
    // GGX distribution with Kelemen's visibility term.
    var glint = a2 / (PI * lobe * lobe) * fresnel * saturate(dot(rippled, to_light))
        / (4.0 * max(l_dot_h * l_dot_h, 1e-4));
    // Shadows are only worth sampling where the glint shows.
    if glint > 1e-3 && ((*light).flags & DIRECTIONAL_LIGHT_FLAGS_SHADOWS_ENABLED_BIT) != 0u {
        let view_z = (view.view_from_world * vec4(position, 1.0)).z;
        glint *= fetch_directional_shadow(0u, vec4(position, 1.0), normal, view_z, frag_coord.xy);
    }
    return sunlight(position) * glint * view.exposure;
}

// What the eye sees at the front side of a water face at `position` with face normal
// `normal`: reflected sky and sun over the lit texture `color` over the water body over the
// bed behind it. `sky_light` and `lamp` are the face's light levels (0..1) and
// `exposure_scale` the terrain's relative exposure. Returns straight alpha, so standard
// blending lets through only the bed's light that crosses the water.
fn water_above(
    color: vec4<f32>,
    frag_coord: vec4<f32>,
    position: vec3<f32>,
    normal: vec3<f32>,
    sky_light: f32,
    lamp: f32,
    exposure_scale: f32,
) -> vec4<f32> {
    let to_eye = view.world_position - position;
    let distance = length(to_eye);
    let eye = to_eye / distance;
    // Share of the bed's light that crosses the water to the surface.
    var through = 1.0;
    @if(DEPTH_PREPASS) {
        let depth = prepass_depth(frag_coord, 0u);
        // Reverse Z puts the sky at depth 0.
        // shortcut: the path runs straight from the surface to the bed, so air the ray crosses
        // in between, under a glass floor or past the side of a water step, counts as water;
        // end the path at the water's lower bound if such scenes look too dark in play.
        var path = BOTTOMLESS;
        if depth > 0.0 {
            let bed = position_ndc_to_world(vec3(frag_coord_to_ndc(frag_coord).xy, depth));
            path = max(length(bed - view.world_position) - distance, 0.0);
        }
        through = transmission(path);
    }
    // A pixel's angular size, stretched along the surface as the view grazes it.
    let pixel = 2.0 / (view.clip_from_view[1][1] * view.viewport.w);
    let footprint = distance * pixel / max(abs(dot(eye, normal)), 0.01);
    let rippled = wave_normal(position, normal, footprint);
    let fresnel = WATER_F0 + (1.0 - WATER_F0) * pow(1.0 - saturate(dot(rippled, eye)), 5.0);
    var mirrored = reflect(-eye, rippled);
    // Ripples can tip a grazing reflection below the horizon; fold it back into the sky.
    mirrored.y = abs(mirrored.y);
    // Covered water reflects less sky, as it scatters less skylight.
    let shine = sky_color(mirrored).rgb * (fresnel * sky_light * sky_light)
        + sun_glint(position, normal, rippled, eye, frag_coord);
    // Light entering the surface past the reflection and the texture.
    let entering = (1.0 - fresnel) * (1.0 - color.a);
    let alpha = 1.0 - entering * through;
    let rgb = shine + (1.0 - fresnel) * color.a * color.rgb
        // Scattering is computed at EV 13; the reflected sky and the glint already carry
        // view.exposure.
        + entering * (1.0 - through) * water_scatter(water_tint(position.xz), sky_light, lamp)
            * exposure_scale;
    return vec4(rgb / max(alpha, 1e-4), alpha);
}
