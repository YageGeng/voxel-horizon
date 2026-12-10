// Block light colors beyond the warm lamp color every block light starts from: light
// sources the player holds, and the colored light flooded through the volume around the eye.
import voxel_render::cell_light::LAMP_COLOR;

// `HeldLight`: where the held light starts, and each hand's block light level (0..15) and
// linear color.
struct HeldLight {
    origin: vec3<f32>,
    main_level: f32,
    main_color: vec3<f32>,
    off_level: f32,
    off_color: vec3<f32>,
    _pad: f32,
}
@group(constants::MATERIAL_BIND_GROUP) @binding(114)
var<storage, read> held_light: HeldLight;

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
