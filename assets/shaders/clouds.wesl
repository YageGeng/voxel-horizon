// Alpha-composite the weather layer over the physical atmosphere and night sky.
import bevy_pbr::render::{
    forward_io::{Vertex, decompress_vertex},
    mesh_view_bindings::{lights, view},
    view_transformations::position_world_to_clip
};
@if(DEPTH_PREPASS)
import bevy_pbr::prepass::utils::prepass_depth;
@if(DEPTH_PREPASS)
import bevy_pbr::render::view_transformations::{frag_coord_to_ndc, position_ndc_to_world};
import voxel_render::water_optics::sky_light;
import voxel_render::weather_sky::{CLOUD_BASE, CLOUD_DEPTH, CLOUD_REACH, cloud_view};
import voxel_render::cell_light::relative_exposure;

struct CloudVertex {
    @builtin(position) position: vec4<f32>,
    @location(0) ray: vec3<f32>,
}

// Keep the sky box behind the mountains from the ground. Above cloud base,
// lift its floor to the first possible cloud so the terrain and void skirt
// below the deck no longer mask the entire cloud pass.
@vertex
fn vertex(input: Vertex) -> CloudVertex {
    var ray = decompress_vertex(input, input.instance_index).position;
    let eye = view.world_position;
    if ray.y < 0.0 && eye.y > CLOUD_BASE {
        // Stay outside the near plane without leaving a horizon-wide gap inside a bank.
        ray.y = min(-0.25, CLOUD_BASE + CLOUD_DEPTH - eye.y);
    }
    return CloudVertex(position_world_to_clip(eye + ray), ray);
}

// Integrate the active weather along this view ray before drawing glass and precipitation.
@fragment
fn fragment(in: CloudVertex) -> @location(0) vec4<f32> {
    let ray = normalize(in.ray);
    var sun = vec3(0.0, 1.0, 0.0);
    if lights.n_directional_lights > 0u {
        sun = lights.directional_lights[0].direction_to_light;
    }
    // Fixed interleaved sampling breaks coherent bands without flickering
    // when motion vectors and temporal antialiasing are disabled.
    let budget = u32(sky_light.drift.z);
    let sequence = fract(52.982 * fract(dot(in.position.xy, vec2(0.06711056, 0.00583715))));
    let phase = select(0.0, sequence - 0.5, budget > 1u);
    var limit = 0.0;
    if view.world_position.y > CLOUD_BASE && ray.y < 0.0 {
        // Terrain already applied its rain and haze. Clip the foreground
        // cloud at nearby opaque objects, including peaks piercing the deck.
        limit = CLOUD_REACH;
        @if(DEPTH_PREPASS) {
            let depth = prepass_depth(in.position, 0u);
            if depth > 0.0 {
                let surface = position_ndc_to_world(vec3(frag_coord_to_ndc(in.position).xy, depth));
                limit = min(limit, distance(surface, view.world_position));
            }
        }
    }
    let clouds = cloud_view(ray, sun, budget, phase, limit);
    return vec4(clouds.rgb * relative_exposure(view.exposure), clouds.a);
}
