import bevy_render::view::View;
import super::cell_light::LAMP_COLOR;
import super::voxel_biome::biome_color;

// Linear-light equivalents of the water color sRGB(0.10, 0.42, 0.51), the scattering of water
// with the plains tint.
const WATER_COLOR = vec3(0.01002, 0.14732, 0.22341);
// Tint at which water scatters `WATER_COLOR`: the linear plains water tint sRGB(63, 118, 228)
// the color was tuned with. Any other tint, including a later edit of the plains tint,
// scales the scattering by its ratio to this one. Also stands in where the biome map has no
// tint yet.
const WATER_TINT = vec3(0.04970, 0.18116, 0.77584);

// `SkyLight`: the sky's light on open ground relative to the midday sun, white by day,
// reddening at dusk and a dark blue at night; the share of Bevy's ambient light water faces
// take (`DayTime::water_ambient`), which dims their texture with the scattering; the cave
// brightness option; and the share of the day's light that is up, 1 at noon and 0 at night.
struct SkyLight {
    light: vec3<f32>,
    water_ambient: f32,
    cave_brightness: f32,
    daylight: f32,
    // Vanilla `visual/sky_light_factor`, which scales the sky's light in classic rendering.
    sky_factor: f32,
    // A lightning return stroke, the horizontal wind, cloud fraction and precipitation.
    flash: f32,
    air: vec4<f32>,
    // Pressure-field translation in blocks, cloud sampling budget and snow fraction.
    drift: vec4<f32>,
    // Top-of-atmosphere key light in noon units and an eight-second wind phase.
    beam: vec4<f32>,
    // Previous wind and phase for temporal reprojection of bending plants.
    previous_wind: vec4<f32>,
}
// Every voxel pipeline binds it at this slot, like the biome map.
@group(constants::MATERIAL_BIND_GROUP) @binding(111)
var<storage, read> sky_light: SkyLight;

// The tileable ripple normal map (`WaterNormals`): RG = 0.5 + 0.5·n.xz of an upward normal,
// B = height. Linear data with a repeating sampler; `water_normals` reads it.
@group(constants::MATERIAL_BIND_GROUP) @binding(112)
var water_normal: texture_2d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(113)
var water_normal_sampler: sampler;

// Linear water tint of the biome at block column `xz`.
fn water_tint(xz: vec2<f32>) -> vec3<f32> {
    // `BiomeTint::Water`.
    let biome = biome_color(xz, 3u);
    return mix(WATER_TINT, biome.rgb, biome.a);
}

// Light that water of linear biome tint `tint`, lit by sky and block light levels `sky` and
// `lamp` (0..1), scatters toward the eye, per unit of its opacity, at EV 13. Scattering follows
// the tint, so each biome's water keeps the hue of its surface, and its sky term the sky's
// light at the time of day, so water darkens at night with the ground around it. Callers
// scale the result by `relative_exposure` of their view.
fn water_scatter(tint: vec3<f32>, sky: f32, lamp: f32) -> vec3<f32> {
    // Water keeps the squared sky light of the old cell model; see `water_light`.
    return WATER_COLOR / WATER_TINT * water_light(tint * sky_light.light, tint, sky, lamp, 1.0);
}

// Light of a water cell, which keeps the model water was tuned under: the sky's light `lit`
// dimmed by the squared sky level, plus the warm squared block light, scaled by
// `exposure_scale`.
fn water_light(lit: vec3<f32>, albedo: vec3<f32>, sky: f32, lamp: f32, exposure_scale: f32) -> vec3<f32> {
    return lit * (sky * sky) + albedo * LAMP_COLOR * (lamp * lamp * exposure_scale);
}

// Extinction of water per block, which `transmission` attenuates light by.
const WATER_EXTINCTION: f32 = 0.075;
// Length of water assumed for a bed that lies past the loaded world, such as under the sky.
const BOTTOMLESS: f32 = 1e4;

// Beer-Lambert transmission through a distance measured in block units.
fn transmission(path: f32) -> f32 {
    return exp(-WATER_EXTINCTION * path);
}

// Moving water scatters over a limited depth, in blocks, at full current strength.
const AERATED_DEPTH = 2.5;
const CURRENT_SCATTER = 5.5;

// A thin aerated layer scatters direct bed light in a fast sheet. Bound the
// extra path so deep water keeps its usual color and a dry or still ray is unchanged.
fn current_transmission(path: f32, strength: f32) -> f32 {
    return transmission(path + min(path, AERATED_DEPTH) * (CURRENT_SCATTER * strength));
}

// Orthographic rays start on the camera plane at the fragment's lateral offset.
fn ray_origin(camera: View, end: vec3<f32>) -> vec3<f32> {
    if camera.clip_from_view[3][3] == 1.0 {
        let axis = normalize(camera.world_from_view[2].xyz);
        return end - axis * dot(end - camera.world_position, axis);
    }
    return camera.world_position;
}

// Reconstruct a world-space endpoint at the fragment depth for the active camera viewport.
fn surface_position(camera: View, pixel: vec2<f32>, depth: f32) -> vec3<f32> {
    let ndc = ((pixel - camera.main_pass_viewport.xy) / camera.main_pass_viewport.zw - 0.5) * vec2(2.0, -2.0);
    let hit = camera.world_from_clip * vec4(ndc, depth, 1.0);
    return hit.xyz / hit.w;
}
