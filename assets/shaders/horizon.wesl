// Approximate only geometry beyond the full voxel ring. Light, cloud cover,
// water haze and exposure still follow the near-field scene.
import bevy_pbr::render::{forward_io::{Vertex, VertexOutput, decompress_vertex}, mesh_functions, mesh_view_bindings::{lights, view}, view_transformations::position_world_to_clip};
import voxel_render::water_optics::sky_light;
import voxel_render::weather_sky::cloud_shadow;
import voxel_render::cell_light::relative_exposure;
import super::voxel_fog::{apply_fog, fog};
import super::voxel_sun::daylight;
import super::landscape::landscape_color;
import super::water_reflection::sky_reflection;
import super::terrain_shadow::{terrain_visibility, relief};

// X and Y delimit the overlap in blocks; Z is the editable radius in chunks.
@group(constants::MATERIAL_BIND_GROUP) @binding(100)
var<uniform> overlap: vec4<f32>;

// Sink just the leading edge below the voxel surface. This keeps edits fully
// visible and avoids coplanar water on the long, perfectly level coastlines.
@vertex
fn vertex(input: Vertex) -> VertexOutput {
    let v = decompress_vertex(input, input.instance_index);
    let transform = mesh_functions::get_world_from_local(input.instance_index);
    var point = mesh_functions::mesh_position_local_to_world(transform, vec4(v.position, 1.0));
    let distance_to_eye = length(point.xz - view.world_position.xz);
    let weight = 1.0 - smoothstep(overlap.x, overlap.y + 8.0, distance_to_eye);
    point.y -= 0.68 + 17.0 * weight * weight;
    var out: VertexOutput;
    out.position = position_world_to_clip(point.xyz);
    // Preserve natural height separately from the lowered overlap lip.
    out.world_position = vec4(point.xyz, v.position.y);
    out.world_normal = v.normal;
    out.color = v.color;
    @if(VERTEX_OUTPUT_INSTANCE_INDEX)
    out.instance_index = input.instance_index;
    return out;
}

// A diffuse slope term keeps ridges readable. Reduce the direct term on trees,
// where much of the light is absorbed or occluded by inner branches.
@fragment
fn fragment(in: VertexOutput) -> @location(0) vec4<f32> {
    let point = in.world_position.xyz;
    // Derivatives must be evaluated before any pixel in a quad can be discarded.
    let footprint = fwidth(in.world_position.w);
    let distance_to_eye = length(point.xz - view.world_position.xz);
    if distance_to_eye < overlap.x || distance_to_eye > fog.border_end + 1.0 {
        discard;
    }
    let tree = abs(in.color.a - 1.0) < 0.001;
    if tree && length(floor(point.xz / 32.0) - floor(view.world_position.xz / 32.0)) <= overlap.z {
        discard;
    }
    let scale = relative_exposure(view.exposure);
    var normal = normalize(in.world_normal);
    let to_eye = normalize(view.world_position - point);
    if !tree && in.color.a < 0.5 {
        // Approximate the ratio of riser to tread seen along the ray. Fall
        // back to the smooth geometric normal once steps become subpixel.
        let face = max(0.0, dot(to_eye.xz, normal.xz));
        let coverage = face / max(face + max(0.0, to_eye.y * normal.y), 0.001);
        let phase = abs(2.0 * fract(in.world_position.w - 0.5) - 1.0);
        let filter_width = max(0.02, footprint * 0.66);
        let side = 1.0 - smoothstep(coverage - filter_width, coverage + filter_width, phase);
        let wall = normalize(vec3(normal.x, 0.001, normal.z));
        let step_normal = normalize(mix(vec3(0.0, 1.0, 0.0), wall, side));
        let strength = smoothstep(0.02, 0.21, length(normal.xz))
            * (1.0 - smoothstep(0.33, 1.05, footprint));
        normal = normalize(mix(normal, step_normal, 0.77 * strength));
    }
    var sun = vec3(0.0, 1.0, 0.0);
    if lights.n_directional_lights > 0u {
        sun = lights.directional_lights[0].direction_to_light;
    }
    let shade = terrain_visibility(point, sun, 1.0);
    let beam = sky_light.beam.rgb * daylight(point) * cloud_shadow(point, sun) * shade;
    let diffuse = max(dot(sun, normal), 0.0);
    let ambient = 0.45 * lights.ambient_color.rgb * view.exposure;
    let bounce = sky_light.light * (0.14 + 0.24 * max(normal.y, 0.0));
    let direct = select(1.82, 1.52, tree) * diffuse * beam;
    // Reuse the natural block palette, attenuating subpixel grain at distance.
    let painted = landscape_color(floor(point), in.color.rgb, tree || in.color.g > in.color.r);
    let grain = (1.0 - smoothstep(420.0, 1110.0, distance_to_eye)) * select(1.0, 0.1, in.color.a > 1.5);
    let pigment = mix(in.color.rgb, painted, grain);
    var color = pigment * (ambient + (bounce + direct) * scale);
    color *= 1.0 - sky_light.air.w * (1.0 - sky_light.drift.w) * 0.18;
    color += in.color.rgb * sky_light.flash * scale;
    // A soft footprint under each crown keeps the stem connected to its slope.
    if !tree && in.color.a < 0.5 {
        let canopy = relief(point.xz).y;
        color *= 1.0 - 0.36 * smoothstep(0.0, 11.0, canopy);
    }
    // Ripples become subpixel out here. The same grazing reflection and
    // atmospheric sky as the water pass avoid a turquoise ring at the seam.
    if in.color.a > 1.5 {
        let ray = -to_eye;
        let reflected = vec3(ray.x, abs(ray.y), ray.z);
        let fresnel = 0.02 + 0.98 * pow(1.0 - saturate(abs(ray.y)), 5.0);
        // A steep cascade reflects broken water, unlike a level lake.
        let mirror = mix(0.14, 1.0, smoothstep(0.93, 0.999, normal.y));
        let surface = mix(color, sky_reflection(reflected, 1.0), fresnel * mirror);
        color = mix(color, surface, smoothstep(1.5, 2.0, in.color.a));
    }
    return apply_fog(vec4(color, 1.0), point, 1.0, 0.0, scale);
}
