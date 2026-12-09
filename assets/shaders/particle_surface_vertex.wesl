// Hanabi meshes are double-sided; only the authored front face contributes to a fragment.
let angle = f32(pcg_hash(particle.u32_1) >> 8u) * (6.2831853 / 16777216.0);
axis_x = vec3<f32>(cos(angle), 0.0, -sin(angle));
axis_z = vec3<f32>(sin(angle), 0.0, cos(angle));
let normal_world = normalize(axis_x * vertex_normal.x + axis_y * vertex_normal.y + axis_z * vertex_normal.z);
let surface_position = position + (axis_x * vertex_position.x + axis_y * vertex_position.y + axis_z * vertex_position.z) * size;
let to_eye = select(get_camera_position_effect_space() - surface_position, view.world_from_view[2].xyz, view.clip_from_view[3].w == 1.0);
if size.x <= 0.0 || dot(normal_world, to_eye) <= 0.0 {
    out.position = vec4<f32>(0.0, 0.0, 0.0, 1.0);
    return out;
}

// Each face's four vertices share the same record and selected opaque texel for the particle's life.
let face_corner = u32(vertex_uv.x);
let face = face_corner & ~3u;
let corner = face_corner & 3u;
let list = u32(vertex_uv.y);
let encoded_count = surface_word(list);
let sample_index = particle.u32_1 % (encoded_count & 0x7FFFFFFFu);
var cell = sample_index;
if (encoded_count & 0x80000000u) == 0u {
    cell = surface_word(list + 1u + sample_index);
}
let edge = textureDimensions(material_texture_2).x;
let along = vec2<f32>(select(0.25, 0.75, corner == 1u || corner == 2u), select(0.25, 0.75, corner >= 2u));
let p = (vec2<f32>(vec2<u32>(cell % edge, cell / edge)) + along) / f32(edge);
let bottom = mix(surface_uv(face + 4u), surface_uv(face + 6u), p.x);
let top = mix(surface_uv(face + 10u), surface_uv(face + 8u), p.x);
out.uv = mix(bottom, top, p.y);

let paint = surface_word(face + 1u);
let biome = (paint >> 25u) & 3u;
var tint = bevy_render::color_operations::srgb_to_linear(unpack4x8unorm(paint).rgb);
if biome > 0u {
    let map_uv = voxel_render::biome_grid::biome_uv(particle.position.xz);
    let local_tint = textureSampleLevel(material_texture_4, material_sampler_4, map_uv, i32(biome - 1u), 0.0);
    tint = mix(tint, local_tint.rgb, local_tint.a);
}

// Use the same squared sky and warm block-light terms as the terrain fragment pipeline.
let sky = 1.0 - f32((particle.u32_0 >> 4u) & 15u) / 15.0;
let lamp = f32(particle.u32_0 & 15u) / 15.0;
let sun = particle.f32x4_0;
var directional = max(dot(normal_world, sun.xyz), 0.0);
@if(VOXEL_PARTICLE_SCENE)
if directional > 0.0 && (paint & 0x01000000u) != 0u {
    directional *= particle_shadow(surface_position, normal_world);
}
let shade = select(1.0, 0.45 + 0.55 * directional, (paint & 0x01000000u) != 0u);
let exposure_scale = voxel_render::cell_light::relative_exposure(view.exposure);
let illumination = voxel_render::cell_light::illuminate_cell(
    surface_skylight(sun, shade, exposure_scale),
    vec3<f32>(1.0),
    sky,
    lamp,
    exposure_scale,
);
let base_layer = surface_word(face);
let frames = max(1u, surface_word(face + 2u));
let duration = max(1u, surface_word(face + 3u));
let frame = (u32(sim_params.virtual_time * 1000.0) / duration) % frames;
// The interpolated fourth channel is constant across the quad and carries its array layer.
color = vec4<f32>(tint * illumination, f32(base_layer + frame));
