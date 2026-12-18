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
    // Debris and terrain use the same discrete biome ID and palette.
    let local_tint = voxel_render::biome_grid::biome_swatch(material_texture_4, material_texture_5, particle.position.xz, biome);
    tint = mix(tint, local_tint.rgb, local_tint.a);
}

// Light like terrain: sky light shares out the ambient light and the sunlight the shadow
// map lets through, caves keep their dim floor at the default brightness, and block light
// dims under the daytime sky. Without the scene's shadow cascades nothing shadows the sun,
// so sky light alone keeps it out, as for terrain without shadows.
let sky = 1.0 - f32((particle.u32_0 >> 4u) & 15u) / 15.0;
let lamp = f32(particle.u32_0 & 15u) / 15.0;
let sun = particle.f32x4_0;
// Classic rendering marks its sample with no sun direction and carries its sky factor:
// the classic light of the cell's levels and the face's shade, nothing else.
var illumination: vec3<f32>;
if dot(sun.xyz, sun.xyz) == 0.0 {
    var shade = 1.0;
    if (paint & 0x01000000u) != 0u {
        shade = voxel_render::classic::face_shade(normal_world);
    }
    illumination = voxel_render::classic::classic_light(sky, lamp, sun.w, shade);
} else {
    var beyond = 1.0;
    @if(VOXEL_PARTICLE_SCENE) {
        beyond = particle_beyond(surface_position);
    }
    let shares = voxel_render::cell_light::light_shares(sky, beyond, 1.0);
    var directional = 1.0;
    if (paint & 0x01000000u) != 0u {
        directional = max(dot(normal_world, sun.xyz), 0.0);
        @if(VOXEL_PARTICLE_SCENE)
        if directional > 0.0 {
            directional *= particle_shadow(surface_position, normal_world);
        }
    }
    let day = 0.45 * shares.ambient + 0.55 * directional * shares.direct;
    let exposure_scale = voxel_render::cell_light::relative_exposure(view.exposure);
    let block = voxel_render::cell_light::LAMP_COLOR * (lamp * lamp * voxel_render::cell_light::lamp_dim(sky, 1.0 - sun.w));
    illumination = voxel_render::cell_light::illuminate_cell(
        surface_skylight(sun, day, shares.ambient, exposure_scale),
        vec3<f32>(1.0),
        shares,
        block,
        exposure_scale,
    );
}
// Match terrain across clock wraps. The update pass copies Bevy's wrapped seconds to f32_1.
let animation = vec2<u32>(surface_word(face + 2u), surface_word(face + 3u));
let layer = frame_layer(surface_word(face), animation, particle.f32_1);
// The interpolated fourth channel is constant across the quad and carries its array layer.
color = vec4<f32>(tint * illumination, f32(layer));
