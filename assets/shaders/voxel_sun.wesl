// Sunlight that reaches a point, as Bevy's PBR direct light sees it: the sun's color dimmed
// by the air it crosses and by the share of its disk above the horizon, so what the sun
// lights reddens at dusk and goes dark once it has set.
import bevy_pbr::atmosphere::functions::{calculate_visible_sun_ratio, clamp_to_surface};
import bevy_pbr::render::mesh_view_bindings::{lights, view};
import bevy_pbr::render::mesh_view_types::DIRECTIONAL_LIGHT_FLAGS_SHADOWS_ENABLED_BIT;
import bevy_pbr::render::shadows::fetch_directional_shadow;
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

// Share (0..1) of the first directional light reaching world `point` past its cascaded
// shadow maps, drawn at screen `pixel`; `normal` biases the lookup off the surface the point
// lies on. All of it while the light casts no shadows.
fn sun_visible(point: vec3<f32>, normal: vec3<f32>, pixel: vec2<f32>) -> f32 {
    if (lights.directional_lights[0].flags & DIRECTIONAL_LIGHT_FLAGS_SHADOWS_ENABLED_BIT) == 0u {
        return 1.0;
    }
    let view_z = (view.view_from_world * vec4(point, 1.0)).z;
    return fetch_directional_shadow(0u, vec4(point, 1.0), normal, view_z, pixel);
}
