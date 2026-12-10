// Hanabi's float material slots can losslessly carry one table word as four RGBA8 bytes.
fn surface_word(address: u32) -> u32 {
    let columns = textureDimensions(material_texture_3).x;
    let coord = vec2<i32>(i32(address % columns), i32(address / columns));
    return pack4x8unorm(textureLoad(material_texture_3, coord, 0));
}

// Baked face UVs are stored bit-for-bit, including negative, repeated and mirrored coordinates.
fn surface_uv(address: u32) -> vec2<f32> {
    return bitcast<vec2<f32>>(vec2<u32>(surface_word(address), surface_word(address + 1u)));
}

// The material table starts with the full-night ambient RGB, sun disk width and relative
// transmittance samples from the horizon to the zenith, at the offsets `SurfaceTable`
// prepends as SURFACE_* constants. Daylight fades with the visible disk; `day` and `night`
// are the shares of daylight and of the night's ambient light the surface takes.
fn surface_skylight(sun: vec4<f32>, day: f32, night: f32, exposure_scale: f32) -> vec3<f32> {
    let full_night = bitcast<vec3<f32>>(vec3<u32>(
        surface_word(SURFACE_NIGHT), surface_word(SURFACE_NIGHT + 1u), surface_word(SURFACE_NIGHT + 2u)));
    let disk = bitcast<f32>(surface_word(SURFACE_DISK));
    let elevation = clamp(sun.y, -1.0, 1.0);
    let visible_disk = clamp(0.5 + asin(elevation) / disk, 0.0, 1.0);
    let index = max(elevation, 0.0) * f32(SURFACE_SKY_STEPS);
    let start = u32(index);
    let lower = unpack4x8unorm(surface_word(SURFACE_SKY + start)).rgb;
    let upper = unpack4x8unorm(surface_word(SURFACE_SKY + min(start + 1u, SURFACE_SKY_STEPS))).rgb;
    // Ambient light reaches surfaces from all directions, as in the terrain's unshaded light term.
    // The daylight table holds shares at EV 13, so `exposure_scale` (relative_exposure of the
    // view) brings it to the view's exposure like terrain.
    return mix(lower, upper, fract(index)) * (day * visible_disk * exposure_scale)
        + full_night * (sun.w * 0.45 * night * view.exposure);
}

// Hanabi's fourth group binds the same cascade texture and per-camera light uniform as terrain.
@if(VOXEL_PARTICLE_SCENE)
@group(3) @binding(0) var<uniform> scene_lights: bevy_pbr::render::mesh_view_types::Lights;
@if(VOXEL_PARTICLE_SCENE)
@group(3) @binding(1) var scene_shadow_map: texture_depth_2d_array;
@if(VOXEL_PARTICLE_SCENE)
@group(3) @binding(2) var scene_shadow_sampler: sampler_comparison;

// Match the renderer's normal/depth bias and reverse-Z projection for each native cascade.
@if(VOXEL_PARTICLE_SCENE)
fn particle_cascade(i: u32, point: vec3<f32>, normal: vec3<f32>) -> f32 {
    let light = &scene_lights.directional_lights[0];
    let cascade = (*light).cascades[i];
    let offset = normal * ((*light).shadow_normal_bias * cascade.texel_size)
        + (*light).direction_to_light * (*light).shadow_depth_bias;
    let clip = cascade.clip_from_world * vec4<f32>(point + offset, 1.0);
    let ndc = clip.xyz / clip.w;
    if clip.w <= 0.0 || any(abs(ndc.xy) > vec2<f32>(1.0)) || ndc.z < 0.0 || ndc.z > 1.0 { return 1.0; }
    let uv = ndc.xy * vec2<f32>(0.5, -0.5) + 0.5;
    return textureSampleCompareLevel(scene_shadow_map, scene_shadow_sampler, uv, i32((*light).depth_texture_base_index + i), ndc.z);
}

// Samples only enabled sun shadows and blends adjacent cascades over Bevy's original overlap.
@if(VOXEL_PARTICLE_SCENE)
fn particle_shadow(point: vec3<f32>, normal: vec3<f32>) -> f32 {
    if scene_lights.n_directional_lights == 0u { return 1.0; }
    let l = &scene_lights.directional_lights[0];
    if ((*l).flags & bevy_pbr::render::mesh_view_types::DIRECTIONAL_LIGHT_FLAGS_SHADOWS_ENABLED_BIT) == 0u { return 1.0; }
    let depth = -(view.view_from_world * vec4<f32>(point, 1.0)).z;
    for (var i = 0u; i < (*l).num_cascades; i++) {
        let far = (*l).cascades[i].far_bound;
        if depth < far {
            let shadow = particle_cascade(i, point, normal);
            let near = (1.0 - (*l).cascades_overlap_proportion) * far;
            if i + 1u < (*l).num_cascades && depth > near {
                return mix(shadow, particle_cascade(i + 1u, point, normal), (depth - near) / (far - near));
            }
            return shadow;
        }
    }
    return 1.0;
}

// How far (0..1) `point` lies past the scene's sun shadow cascades, as terrain's
// `beyond_shadows` measures it: 0 inside, 1 past the last cascade or without sun shadows.
@if(VOXEL_PARTICLE_SCENE)
fn particle_beyond(point: vec3<f32>) -> f32 {
    if scene_lights.n_directional_lights == 0u { return 0.0; }
    let l = &scene_lights.directional_lights[0];
    if ((*l).flags & bevy_pbr::render::mesh_view_types::DIRECTIONAL_LIGHT_FLAGS_SHADOWS_ENABLED_BIT) == 0u || (*l).num_cascades == 0u {
        return 1.0;
    }
    let depth = -(view.view_from_world * vec4<f32>(point, 1.0)).z;
    return voxel_render::cell_light::past_cascades(depth, (*l).cascades[(*l).num_cascades - 1u].far_bound);
}
