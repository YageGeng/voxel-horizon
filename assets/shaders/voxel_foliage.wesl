// Sunlight that passes through foliage and leaves its shaded side, fading with the depth of
// foliage it crossed. The sun's shadow map gives that depth as the distance between the
// surface and the nearest occluder toward the sun, so leaves on the sunward rim of a crown
// glow when backlit while leaves deep inside it stay dark.
import bevy_pbr::render::mesh_view_bindings::{directional_shadow_textures, lights, view};
import bevy_pbr::render::shadows::{get_cascade_index, world_to_directional_light_local};
import bevy_render::maths::PI;
import super::voxel_sun::sunlight;

// Share of the sunlight striking a leaf's far side that it passes on through.
const FOLIAGE_TRANSMISSION: f32 = 0.5;
// Exponential falloff per block of foliage the sunlight crosses before reaching the surface.
const FOLIAGE_DENSITY: f32 = 0.6;

// Blocks of occluder between the sun and `position`; zero outside the sun's shadow cascades.
fn foliage_depth(position: vec3<f32>) -> f32 {
    var depth = 0.0;
    @if(!NO_ARRAY_TEXTURES_SUPPORT) {
        let light = &lights.directional_lights[0];
        let view_z = (view.view_from_world * vec4(position, 1.0)).z;
        let cascade = get_cascade_index(0u, view_z);
        if cascade < (*light).num_cascades {
            let local = world_to_directional_light_local(0u, cascade, vec4(position, 1.0));
            if local.w != 0.0 {
                let size = vec2<f32>(textureDimensions(directional_shadow_textures).xy);
                let occluder = textureLoad(
                        directional_shadow_textures,
                        vec2<i32>(local.xy * size),
                        i32((*light).depth_texture_base_index + cascade),
                        0,
                    );
                // Orthographic shadow depth changes linearly toward the light.
                let per_block = ((*light).cascades[cascade].clip_from_world
                    * vec4((*light).direction_to_light, 0.0)).z;
                depth = max((occluder - local.z) / per_block, 0.0);
            }
        }
    }
    return depth;
}

// Exposed sunlight leaving the shaded side of a foliage surface with color `albedo` and
// world normal `normal` at `position`.
fn foliage_backlight(albedo: vec3<f32>, position: vec3<f32>, normal: vec3<f32>) -> vec3<f32> {
    if lights.n_directional_lights == 0u {
        return vec3(0.0);
    }
    let light = &lights.directional_lights[0];
    // Light entering through the far side, as Lambert's law would light a face turned around.
    let back = saturate(dot(-normal, (*light).direction_to_light));
    if back == 0.0 {
        return vec3(0.0);
    }
    let through = FOLIAGE_TRANSMISSION * exp(-FOLIAGE_DENSITY * foliage_depth(position));
    return albedo * sunlight(position) * (back * through / PI) * view.exposure;
}
