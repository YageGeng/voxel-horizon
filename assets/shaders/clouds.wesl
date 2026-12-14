// Alpha-composite the weather layer over the physical atmosphere and night sky.
import bevy_pbr::render::{forward_io::VertexOutput, mesh_view_bindings::{lights, view}};
import voxel_render::water_optics::sky_light;
import voxel_render::weather_sky::cloud_ray;
import voxel_render::cell_light::relative_exposure;

// Integrate the active weather along this view ray before drawing glass and precipitation.
@fragment
fn fragment(in: VertexOutput) -> @location(0) vec4<f32> {
    let ray = normalize(in.world_position.xyz - view.world_position);
    var sun = vec3(0.0, 1.0, 0.0);
    if lights.n_directional_lights > 0u {
        sun = lights.directional_lights[0].direction_to_light;
    }
    // Fixed interleaved sampling breaks coherent bands without flickering
    // when motion vectors and temporal antialiasing are disabled.
    let budget = u32(sky_light.drift.z);
    let sequence = fract(52.982 * fract(dot(in.position.xy, vec2(0.06711056, 0.00583715))));
    let phase = select(0.0, sequence - 0.5, budget > 1u);
    let clouds = cloud_ray(view.world_position, ray, sun, budget, phase);
    return vec4(clouds.rgb * relative_exposure(view.exposure), clouds.a);
}
