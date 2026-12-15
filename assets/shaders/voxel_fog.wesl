// Air fog over voxel surfaces: cave fog, a height haze with the morning mist, the sun's glow
// in them, and a border fog that fades terrain out before the edge of the loaded world. The
// haze and border fog take the color of the sky the atmosphere's environment cubemap holds
// along the view ray, raised to just above the horizon for rays looking down: haze scatters
// skylight, not the ground under the horizon. Under the horizon the void skirt beyond the
// terrain takes the same color, so fully faded terrain matches whatever lies behind it.
import bevy_pbr::render::mesh_view_bindings::{light_probes, view};
@if(ENVIRONMENT_MAP)
import bevy_pbr::render::mesh_view_bindings::environment_map_sampler;
@if(ENVIRONMENT_MAP && MULTIPLE_LIGHT_PROBES_IN_ARRAY)
import bevy_pbr::render::mesh_view_bindings::specular_environment_maps;
@if(ENVIRONMENT_MAP && !MULTIPLE_LIGHT_PROBES_IN_ARRAY)
import bevy_pbr::render::mesh_view_bindings::specular_environment_map;
import bevy_render::maths::quat_rotate;
import voxel_render::weather_sky::{distant_rain, rain_light};
import voxel_render::water_optics::sky_light;
import voxel_render::fog_layers::{TerrainFog, border_fade, height_optical_depth};
@if(VOXEL_CAVE_FOG)
import voxel_render::cell_light::LAMP_COLOR;
@if(VOXEL_SUN_GLOW)
import voxel_render::fog_layers::hg;
@if(VOXEL_SUN_GLOW)
import bevy_pbr::render::mesh_view_bindings::lights;
@if(VOXEL_SUN_GLOW)
import super::voxel_sun::sunlight;

// The shared fog buffer every voxel material binds.
@group(constants::MATERIAL_BIND_GROUP) @binding(107)
var<storage, read> fog: TerrainFog;

// Cave fog's color at EV 13: the dark blue-grey Complementary sinks cave distance into.
const CAVE_FOG = vec3(0.13, 0.13, 0.15);
// Lamp light the cave fog scatters, as a share of a lamp-15 cell's warm light.
const CAVE_GLOW: f32 = 0.5;
// The thickest cave fog ever gets, so the farthest walls still show.
const CAVE_MAX: f32 = 0.9;
// Extinction of cave fog per block.
const CAVE_EXTINCTION: f32 = 0.015;
// Share of the exposed sun that haze and mist scatter toward the eye at the phase peak.
const SUN_GLOW: f32 = 0.05;
// Forward scattering of the glow: high, so it gathers around the sun.
const SUN_GLOW_G: f32 = 0.75;
// Least slope, about one degree above the horizon, of the direction fog takes its sky color
// from; rays looking lower are raised to it.
const HORIZON_SLOPE: f32 = 0.02;

// Exposed sky radiance along `dir`, with alpha 1, or zero when the view has no environment map.
fn sky_color(dir: vec3<f32>) -> vec4<f32> {
    var color = vec4(0.0);
    @if(ENVIRONMENT_MAP) {
        if light_probes.view_cubemap_index >= 0 {
            var cube_dir = quat_rotate(light_probes.view_rotation, dir);
            // Cube maps are left-handed.
            cube_dir.z = -cube_dir.z;
            var radiance: vec3<f32>;
            @if(MULTIPLE_LIGHT_PROBES_IN_ARRAY)
            radiance = textureSampleLevel(
                    specular_environment_maps[light_probes.view_cubemap_index],
                    environment_map_sampler,
                    cube_dir,
                    0.0,
                ).rgb;
            @if(!MULTIPLE_LIGHT_PROBES_IN_ARRAY)
            radiance = textureSampleLevel(specular_environment_map, environment_map_sampler, cube_dir, 0.0).rgb;
            color = vec4(radiance * light_probes.intensity_for_view * view.exposure, 1.0);
        }
    }
    return color;
}

// Exposed sunlight the haze scatters toward the eye along `dir`, brightest looking into the
// sun and gone once the sun has set.
@if(VOXEL_SUN_GLOW)
fn sun_glow(dir: vec3<f32>) -> vec3<f32> {
    if lights.n_directional_lights == 0u {
        return vec3(0.0);
    }
    let toward = dot(normalize(dir), lights.directional_lights[0].direction_to_light);
    return sunlight(view.world_position) * (view.exposure * hg(toward, SUN_GLOW_G) * SUN_GLOW);
}

// Fogs the lit `color` of a surface at `position` whose sky and block light levels are
// `sky_light` and `block_light` (0..1); `exposure_scale` is the view's `relative_exposure`.
// Layers stack in a fixed order: cave fog, then haze and mist, then the border fade.
fn apply_fog(
    color: vec4<f32>,
    position: vec3<f32>,
    sky_level: f32,
    block_light: f32,
    exposure_scale: f32,
) -> vec4<f32> {
    let ray = position - view.world_position;
    let horizontal = length(ray.xz);
    var rgb = color.rgb;
    // Cave fog needs no sky color, so it applies before views without one return.
    // Fog values are the same for every fragment, so these branches never diverge.
    @if(VOXEL_CAVE_FOG) {
        if fog.cave > 0.0 {
            let thickness = fog.cave * CAVE_MAX * (1.0 - exp(-CAVE_EXTINCTION * length(ray)));
            let lit = CAVE_FOG + LAMP_COLOR * (block_light * block_light * CAVE_GLOW);
            rgb = mix(rgb, lit * exposure_scale, thickness);
        }
    }
    // Haze and mist scatter skylight, so rays looking down take the sky just above the
    // horizon: the sky map's ground below the horizon would otherwise tint the fog below the
    // eye's horizon, a seam that follows the eye across the terrain. The floor keeps a ray
    // straight down from folding into a zero direction.
    let lift = max(HORIZON_SLOPE * horizontal, 1e-4);
    let air = sky_color(vec3(ray.x, max(ray.y, lift), ray.z));
    if air.a == 0.0 {
        return vec4(rgb, color.a);
    }
    // Haze and mist share one transmittance: their optical depths add.
    var depth = height_optical_depth(fog.haze, view.world_position, ray);
    @if(VOXEL_MIST) {
        if fog.mist.density > 0.0 {
            depth += height_optical_depth(fog.mist, view.world_position, ray);
        }
    }
    // High ridges rise above the low valley mist. A thinner atmospheric
    // layer still separates them by distance when the horizon opens up.
    let distant = smoothstep(460.0, 760.0, fog.border_end);
    depth += 0.00036 * horizontal * distant * (fog.haze.density / 0.0012);
    // Rain reduces visibility even after the thin morning mist has dispersed.
    let wet = sky_light.air.w;
    depth += horizontal * wet * (0.011 + 0.006 * sky_light.drift.w);
    let storm = mix(air.rgb, rain_light(wet) * exposure_scale, min(0.98, 0.88 * wet + 0.14 * sky_light.air.z));
    var scattered = storm;
    @if(VOXEL_SUN_GLOW) {
        scattered += sun_glow(ray);
    }
    // Haze in caves and under canopies scatters little skylight, like the surface itself.
    rgb = mix(rgb, scattered * sky_level * sky_level, 1.0 - exp(-depth));
    // The border fades into the same air: the sky above the horizon, and under it the void
    // skirt beyond the terrain, which this fade covers entirely.
    let border = border_fade(fog, horizontal);
    rgb = mix(rgb, storm, border);
    // Only rain in front of this surface can obscure it. Fade to the sky's full
    // curtain with the border, and keep sheltered surfaces from glowing in caves.
    let rain = distant_rain(ray, horizontal, border);
    rgb = mix(rgb, rain.rgb * exposure_scale * mix(sky_level * sky_level, 1.0, border), rain.a);
    return vec4(rgb, color.a);
}
