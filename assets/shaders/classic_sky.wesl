// The classic sky over the background of a classic view: the sky color along each pixel's
// view direction, or the water fog while the eye is under water. The pipeline's depth test
// keeps it to pixels where nothing opaque was drawn.
import bevy_core_pipeline::fullscreen_vertex_shader::FullscreenVertexOutput;
import bevy_pbr::render::mesh_view_bindings::{lights, view};
import voxel_render::classic::{classic_sky_color, water_fog_color};

@fragment
fn fragment(in: FullscreenVertexOutput) -> @location(0) vec4<f32> {
    var to_sun = vec3(0.0, 1.0, 0.0);
    if lights.n_directional_lights > 0u {
        to_sun = lights.directional_lights[0].direction_to_light;
    }
    // Open water fades into the same fog as the terrain under it.
    @if(CLASSIC_UNDERWATER) {
        return vec4(water_fog_color(to_sun), 1.0);
    }
    // A point of the pixel on the near plane gives its view direction.
    let ndc = in.uv * vec2(2.0, -2.0) + vec2(-1.0, 1.0);
    let near = view.world_from_clip * vec4(ndc, 1.0, 1.0);
    let dir = near.xyz / near.w - view.world_position;
    return vec4(classic_sky_color(dir, to_sun), 1.0);
}
