// Air fog over voxel surfaces: a height haze, and a border fog that fades terrain out
// before the edge of the loaded world. Both take the color the sky pass draws along the
// view ray, read from the atmosphere's environment cubemap, so fully faded terrain matches
// whatever lies behind it.
import bevy_pbr::render::mesh_view_bindings::{light_probes, view};
@if(ENVIRONMENT_MAP)
import bevy_pbr::render::mesh_view_bindings::environment_map_sampler;
@if(ENVIRONMENT_MAP && MULTIPLE_LIGHT_PROBES_IN_ARRAY)
import bevy_pbr::render::mesh_view_bindings::specular_environment_maps;
@if(ENVIRONMENT_MAP && !MULTIPLE_LIGHT_PROBES_IN_ARRAY)
import bevy_pbr::render::mesh_view_bindings::specular_environment_map;
import bevy_render::maths::quat_rotate;

// Mirrors `TerrainFog` in voxel-render.
struct TerrainFog {
    border_start: f32,
    border_end: f32,
    haze_density: f32,
    haze_floor: f32,
    haze_height: f32,
}

// The shared fog buffer every voxel material binds.
@group(constants::MATERIAL_BIND_GROUP) @binding(107)
var<storage, read> fog: TerrainFog;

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

// Fogs the lit `color` of a surface at `position` whose sky light level is `sky_light` (0..1).
fn apply_fog(color: vec4<f32>, position: vec3<f32>, sky_light: f32) -> vec4<f32> {
    let ray = position - view.world_position;
    let distance = length(ray);
    let reach = saturate(
            (length(ray.xz) - fog.border_start) / max(fog.border_end - fog.border_start, 1.0),
        );
    let border = reach * reach * (3.0 - 2.0 * reach);
    // The sky along the ray, which is what fully faded terrain must match.
    let sky = sky_color(ray);
    if sky.a == 0.0 {
        return color;
    }
    // Mean haze density along the ray, integrating exp(-(y - floor) / height) from the eye
    // to the surface; a level ray keeps the eye's density. Capping the mean at the floor's
    // density stops it growing without bound in deep caves.
    let rise = ray.y / fog.haze_height;
    var mean = exp((fog.haze_floor - view.world_position.y) / fog.haze_height);
    if abs(rise) > 1e-3 {
        mean *= (1.0 - exp(-rise)) / rise;
    }
    let haze = 1.0 - exp(-fog.haze_density * distance * min(mean, 1.0));
    // Haze in caves and under canopies scatters little skylight, like the surface itself.
    var rgb = mix(color.rgb, sky.rgb * sky_light * sky_light, haze);
    rgb = mix(rgb, sky.rgb, border);
    return vec4(rgb, color.a);
}
