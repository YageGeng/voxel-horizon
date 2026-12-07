// Sunlight that reaches a point, as Bevy's PBR direct light sees it: the sun's color dimmed
// by the air it crosses and by the share of its disk above the horizon, so what the sun
// lights reddens at dusk and goes dark once it has set.
import bevy_pbr::atmosphere::functions::{calculate_visible_sun_ratio, clamp_to_surface};
import bevy_pbr::render::mesh_view_bindings::lights;
@if(ATMOSPHERE)
import bevy_pbr::render::mesh_view_bindings::atmosphere;
@if(ATMOSPHERE)
import bevy_pbr::render::pbr_lighting::sample_transmittance_lut;

// Share of the first directional light that crosses the air to world `position`, relative
// to the same light overhead when `relative`; all of it without an atmosphere.
fn sun_path(position: vec3<f32>, relative: bool) -> vec3<f32> {
    var share = vec3(1.0);
    @if(ATMOSPHERE) {
        let light = &lights.directional_lights[0];
        let local = clamp_to_surface(atmosphere, (atmosphere.world_to_atmosphere * vec4(position, 1.0)).xyz);
        let r = length(local);
        let mu = dot((*light).direction_to_light, normalize(local));
        share = sample_transmittance_lut(r, mu)
            * calculate_visible_sun_ratio(atmosphere, r, mu, (*light).sun_disk_angular_size);
        if relative {
            share /= max(sample_transmittance_lut(r, 1.0), vec3(1e-4));
        }
    }
    return share;
}

// Color of the first directional light arriving at world `position`.
fn sunlight(position: vec3<f32>) -> vec3<f32> {
    return lights.directional_lights[0].color.rgb * sun_path(position, false);
}

// Daylight at world `position` as a share of the midday sun's: white by day, reddening and
// fading as the sun sets, black once it has.
fn daylight(position: vec3<f32>) -> vec3<f32> {
    return sun_path(position, true);
}
