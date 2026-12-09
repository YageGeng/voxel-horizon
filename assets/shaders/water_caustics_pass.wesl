// Underwater caustics: multiplies every opaque point below the water surface around an
// underwater eye by 1 + caustics, through the pass's blend state, before underwater
// attenuation dims the scene. Group 0 is Bevy's mesh view bind group.
import bevy_core_pipeline::fullscreen_vertex_shader::FullscreenVertexOutput;
import bevy_pbr::prepass::utils::prepass_depth;
import bevy_pbr::render::view_transformations::{frag_coord_to_ndc, position_ndc_to_world};
import super::water_caustics::caustic_light;

// Mirrors `CausticsUniform` in voxel-render.
struct CausticsSettings {
    water_surface: f32,
}

@group(1) @binding(0) var water_normal: texture_2d<f32>;
@group(1) @binding(1) var water_normal_sampler: sampler;
@group(1) @binding(2) var<uniform> settings: CausticsSettings;

@fragment
fn fragment(in: FullscreenVertexOutput) -> @location(0) vec4<f32> {
    let depth = prepass_depth(in.position, 0u);
    // Reverse Z puts the sky at depth 0.
    if depth <= 0.0 {
        return vec4(0.0);
    }
    let point = position_ndc_to_world(vec3(frag_coord_to_ndc(in.position).xy, depth));
    if point.y >= settings.water_surface {
        return vec4(0.0);
    }
    return vec4(caustic_light(water_normal, water_normal_sampler, point, settings.water_surface, in.position.xy), 0.0);
}
