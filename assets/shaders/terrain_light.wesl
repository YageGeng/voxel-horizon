// Terrain has a single celestial light. Bevy still shades the local lights,
// sky probe and ambient term, and supplies the same cascades to all materials.
import bevy_pbr::render::{
    mesh_types::MESH_FLAGS_SHADOW_RECEIVER_BIT,
    mesh_view_bindings::{lights, view},
    mesh_view_types::DIRECTIONAL_LIGHT_FLAGS_SHADOWS_ENABLED_BIT,
    pbr_functions::apply_pbr_lighting,
    pbr_types::PbrInput,
    shadows::fetch_directional_shadow
};
import super::voxel_sun::sunlight;

// Evaluate the BRDF times incident cosine. Integrating the diffuse lobe over
// the hemisphere returns the original albedo. Wet surfaces concentrate glare.
fn reflected_beam(albedo: vec3<f32>, normal: vec3<f32>, eye: vec3<f32>, ray: vec3<f32>, wet: f32) -> vec3<f32> {
    let inv_pi = 0.318309886;
    let nl = saturate(dot(normal, ray));
    @if(VOXEL_LAMBERT) {
        return albedo * (inv_pi * nl);
    }
    @else {
        // A ray exactly opposite the view has no unique bisector.
        let sum = eye + ray;
        let half_ray = sum * inverseSqrt(max(dot(sum, sum), 1e-7));
        let nh = saturate(dot(normal, half_ray));
        let smoothness = mix(14.0, 72.0, wet);
        let f0 = mix(0.012, 0.042, wet);
        @if(VOXEL_ASHIKHMIN) {
            // The isotropic limit of Ashikhmin-Shirley needs no tangent frame
            // on a voxel face. Cap the grazing-angle denominator at the horizon.
            let nv = saturate(dot(normal, eye));
            let vh = saturate(dot(eye, half_ray));
            let fresnel = f0 + (1.0 - f0) * pow(1.0 - vh, 5.0);
            let diffuse = (28.0 / 23.0) * (1.0 - f0)
                * (1.0 - pow(1.0 - 0.5 * nl, 5.0)) * (1.0 - pow(1.0 - 0.5 * nv, 5.0));
            let specular = (smoothness + 1.0) * fresnel * pow(nh, smoothness)
                / (8.0 * max(vh * max(nl, nv), 0.001));
            return (albedo * diffuse + vec3(specular)) * (inv_pi * nl);
        }
        @else {
            let highlight = f0 * ((smoothness + 8.0) / 8.0) * pow(nh, smoothness);
            return (albedo * (1.0 - f0) + vec3(highlight)) * (inv_pi * nl);
        }
    }
}

// Replace the beam only where Bevy can mask that one light independently.
// Unlit previews, multi-sun scenes and nonreceivers keep their native lighting.
fn terrain_lighting(surface: PbrInput, wet: f32) -> vec4<f32> {
    var fill = surface;
    var beam = vec3(0.0);
    if lights.n_directional_lights == 1u
        && (surface.flags & MESH_FLAGS_SHADOW_RECEIVER_BIT) != 0u
        && (lights.directional_lights[0].flags & DIRECTIONAL_LIGHT_FLAGS_SHADOWS_ENABLED_BIT) != 0u {
        fill.directional_shadow_factor = 0.0;
        let ray = lights.directional_lights[0].direction_to_light;
        // Every BRDF multiplies its beam by a clamped incidence cosine.
        if dot(surface.N, ray) > 0.0 {
            let point = surface.world_position;
            let response = reflected_beam(surface.material.base_color.rgb, surface.N, surface.V, ray, wet);
            let view_z = (view.view_from_world * point).z;
            let visible = fetch_directional_shadow(0u, point, surface.world_normal, view_z, surface.frag_coord.xy);
            beam = response * sunlight(point.xyz) * (visible * surface.directional_shadow_factor * view.exposure);
        }
    }
    let indirect = apply_pbr_lighting(fill);
    return vec4(indirect.rgb + beam, indirect.a);
}
