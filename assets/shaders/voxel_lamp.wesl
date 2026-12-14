// Block light colors beyond the warm lamp color every block light starts from: light
// sources the player holds, and the colored light flooded through the volume around the eye.
import voxel_render::cell_light::LAMP_COLOR;
import bevy_pbr::render::{
    clustered_forward as clustering,
    mesh_view_bindings::{view, clustered_lights},
    mesh_view_types::POINT_LIGHT_FLAGS_SHADOWS_ENABLED_BIT,
    shadows::fetch_point_shadow,
};

// `HeldLight`: where the held light starts, and each hand's block light level (0..15) and
// linear color.
struct HeldLight {
    origin: vec3<f32>,
    main_level: f32,
    main_color: vec3<f32>,
    off_level: f32,
    off_color: vec3<f32>,
    _pad: f32,
    projection: vec4<f32>,
}
@group(constants::MATERIAL_BIND_GROUP) @binding(114)
var<storage, read> held_light: HeldLight;

// Resolve the actual point light in the view's cluster. Culling, a missing
// atlas slot, or other lights in the same view must never select a wrong map.
// X attenuates stationary light, Y the pair of carried lights.
fn local_visibility(world: vec4<f32>, normal: vec3<f32>, pixel: vec2<f32>, ortho: bool) -> vec2<f32> {
    let focus = held_light.projection;
    let delta = focus.xyz - world.xyz;
    let d2 = dot(delta, delta);
    if focus.w == 0.0 || d2 < 0.46 || d2 > 256.0 {
        return vec2(1.0);
    }
    let depth = (view.view_from_world * world).z;
    let index = clustering::view_fragment_cluster_index(pixel, depth, ortho);
    let range = clustering::unpack_clusterable_object_index_ranges(index);
    for (var i = range.first_point_light_index_offset; i < range.first_spot_light_index_offset; i++) {
        let id = clustering::get_clusterable_object_id(i);
        let light = &clustered_lights.data[id];
        if ((*light).flags & POINT_LIGHT_FLAGS_SHADOWS_ENABLED_BIT) == 0u
            || any(abs((*light).position_radius.xyz - focus.xyz) > vec3(0.004)) {
            continue;
        }
        let shadow = fetch_point_shadow(id, world, normal, pixel);
        let incidence = saturate(dot(normal, normalize(delta)));
        let visibility = shadow * (0.46 + 0.54 * incidence);
        if focus.w > 0.0 {
            return vec2(1.0, 0.045 + 0.955 * visibility);
        }
        // The propagated block field still carries bounced light and other
        // emitters. Attenuate only the nearest source's estimated direct share.
        let direct = -focus.w * (1.0 - smoothstep(2.0, 14.0, sqrt(d2)));
        return vec2(1.0 - direct * 0.74 * (1.0 - visibility), 1.0);
    }
    return vec2(1.0);
}

// Blocks a held light loses per block of distance, like Complementary's held lighting: a
// level 14 torch reaches about 11 blocks.
const HELD_FALLOFF: f32 = 1.33;

// The held light reaching world `position`: each hand's level fades with distance from the
// origin, and each hand's color adds times its squared level (0..1). Block light combines
// levels in quadrature and then squares them, so squared levels simply add, each with its
// own color, to the cell's squared block light.
fn held_lamp(position: vec3<f32>) -> vec3<f32> {
    let d = length(position - held_light.origin) * HELD_FALLOFF;
    let main = max(held_light.main_level - d, 0.0) / 15.0;
    let off = max(held_light.off_level - d, 0.0) / 15.0;
    return hand_color(held_light.main_color) * (main * main)
        + hand_color(held_light.off_color) * (off * off);
}

// The color a held source lights with, as the same block would on the ground: its own color
// with the brightest channel 1 while block light is colored, the warm lamp color otherwise.
fn hand_color(color: vec3<f32>) -> vec3<f32> {
    @if(VOXEL_COLORED_LIGHT) {
        return color / max(max(color.r, color.g), max(color.b, 1e-4));
    }
    @else {
        return LAMP_COLOR;
    }
}

// The flooded colored light, in texture axes world x, z, y, wrapping like the volume.
@group(constants::MATERIAL_BIND_GROUP) @binding(115)
var light_volume: texture_3d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(116)
var light_volume_sampler: sampler;

// `ColoredLightImage`'s placement: the window's center and the volume's extent in world
// blocks, x, y, z; a zero extent while colored light is off.
struct LightVolume {
    center: vec3<f32>,
    _pad0: f32,
    extent: vec3<f32>,
    _pad1: f32,
}
@group(constants::MATERIAL_BIND_GROUP) @binding(117)
var<storage, read> light_volume_params: LightVolume;

// How far off the surface the volume is read: into the cell in front of the face.
const VOLUME_OFFSET: f32 = 0.55;
// Flooded light below this, about a millionth of a source, is too faint to hold a color.
const VOLUME_FAINT: f32 = 1e-3;

// The color of block light at a surface at world `position` facing `normal`: the hue of the
// flooded light in the cell in front of it, with the brightest channel 1 like `LAMP_COLOR`.
// Faint light, the window's outer half and a volume that is off fade to `LAMP_COLOR`.
fn block_light_color(position: vec3<f32>, normal: vec3<f32>) -> vec3<f32> {
    let extent = light_volume_params.extent;
    if extent.x <= 0.0 {
        return LAMP_COLOR;
    }
    let point = position + normal * VOLUME_OFFSET;
    // Per-axis distance from the center, 1 at the window's edge.
    let edge = max(max(abs(point.x - light_volume_params.center.x) / (extent.x * 0.5),
        abs(point.y - light_volume_params.center.y) / (extent.y * 0.5)),
        abs(point.z - light_volume_params.center.z) / (extent.z * 0.5));
    let outer = saturate(edge * 2.0 - 1.0);
    let inside = 1.0 - outer * outer;
    if inside <= 0.0 {
        return LAMP_COLOR;
    }
    let light = textureSampleLevel(light_volume, light_volume_sampler, point.xzy / extent.xzy, 0.0).rgb;
    let brightest = max(light.r, max(light.g, light.b));
    if brightest <= 0.0 {
        return LAMP_COLOR;
    }
    // The square root eases the contrast between sources of different strengths.
    let hue = sqrt(light);
    let color = hue / max(hue.r, max(hue.g, hue.b));
    return mix(LAMP_COLOR, color, inside * smoothstep(0.0, VOLUME_FAINT, brightest));
}
