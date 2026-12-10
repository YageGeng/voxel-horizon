// Sunlight that reaches a point, as Bevy's PBR direct light sees it: the sun's color dimmed
// by the air it crosses and by the share of its disk above the horizon, so what the sun
// lights reddens at dusk and goes dark once it has set.
import bevy_pbr::atmosphere::functions::{calculate_visible_sun_ratio, clamp_to_surface};
import bevy_pbr::render::mesh_view_bindings::{lights, view};
import bevy_pbr::render::mesh_view_types::DIRECTIONAL_LIGHT_FLAGS_SHADOWS_ENABLED_BIT;
import bevy_pbr::render::shadows::{get_cascade_index, world_to_directional_light_local};
import voxel_render::cell_light::past_cascades;
import bevy_pbr::render::shadow_sampling::sample_shadow_map_hardware;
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

// The share of the first directional light past cascade `cascade` at world `point`: one
// hardware 2×2 comparison, with Bevy's normal and depth biases so surfaces do not shadow
// themselves. Never Bevy's soft shadow path, whose many samples need TAA to look smooth.
fn sun_cascade(cascade: u32, point: vec3<f32>, normal: vec3<f32>) -> f32 {
    let light = &lights.directional_lights[0];
    let offset = normal * ((*light).shadow_normal_bias * (*light).cascades[cascade].texel_size)
        + (*light).direction_to_light * (*light).shadow_depth_bias;
    let local = world_to_directional_light_local(0u, cascade, vec4(point + offset, 1.0));
    if local.w == 0.0 {
        return 1.0;
    }
    return sample_shadow_map_hardware(local.xy, local.z, i32((*light).depth_texture_base_index + cascade));
}

// Share (0..1) of the first directional light reaching world `point` past its cascaded
// shadow maps; `normal` biases the lookup off the surface the point lies on, and is zero for
// points in the air. Blends into the next cascade over Bevy's cascade overlap, as Bevy's own
// lookup does. All of it while the light casts no shadows or the point lies past the last
// cascade.
fn sun_visible(point: vec3<f32>, normal: vec3<f32>) -> f32 {
    let light = &lights.directional_lights[0];
    if lights.n_directional_lights == 0u || ((*light).flags & DIRECTIONAL_LIGHT_FLAGS_SHADOWS_ENABLED_BIT) == 0u {
        return 1.0;
    }
    let view_z = (view.view_from_world * vec4(point, 1.0)).z;
    let cascade = get_cascade_index(0u, view_z);
    if cascade >= (*light).num_cascades {
        return 1.0;
    }
    let shadow = sun_cascade(cascade, point, normal);
    let far = (*light).cascades[cascade].far_bound;
    let near = (1.0 - (*light).cascades_overlap_proportion) * far;
    if cascade + 1u < (*light).num_cascades && -view_z > near {
        return mix(shadow, sun_cascade(cascade + 1u, point, normal), (-view_z - near) / (far - near));
    }
    return shadow;
}

// How far (0..1) a point at view-space depth `view_z` lies past the sun's shadow cascades,
// as `past_cascades` measures it, where Bevy no longer shadows. 1 while the sun casts no
// shadows, so sky light
// alone keeps it out of caves; 0 without a sun.
fn beyond_shadows(view_z: f32) -> f32 {
    if lights.n_directional_lights == 0u {
        return 0.0;
    }
    let light = &lights.directional_lights[0];
    if ((*light).flags & DIRECTIONAL_LIGHT_FLAGS_SHADOWS_ENABLED_BIT) == 0u || (*light).num_cascades == 0u {
        return 1.0;
    }
    return past_cascades(-view_z, (*light).cascades[(*light).num_cascades - 1u].far_bound);
}
