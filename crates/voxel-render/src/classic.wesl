// Classic rendering while shaders are off, after the classic game: light levels through its
// brightness curve, a warm block light ramp, facing shades, a painted sky and linear fog.
// The classic game multiplies light in gamma space; since that commutes with the gamma
// curve, light here is worked out in gamma space and turned linear once, so it multiplies
// linear texture colors to the same result. Free of bindings, like `fog_layers`.
import bevy_render::color_operations::srgb_to_linear;
import super::fog_layers::TerrainFog;

// Temperate sky at full daylight, in sRGB: the zenith and the horizon.
const ZENITH = vec3(0.47, 0.65, 1.0);
const HORIZON = vec3(0.75, 0.85, 1.0);
// The warm band on the sun's side of the horizon at sunrise and sunset, in sRGB.
const SUNSET = vec3(1.0, 0.55, 0.25);
// Share of the daytime sky left on the darkest night.
const NIGHT_SKY: f32 = 0.02;
// Height of the sun, as the sine of its elevation, below which the sunset band shows.
const SUNSET_HEIGHT: f32 = 0.35;
// Height of a view direction above the horizon over which the sunset band fades out.
const SUNSET_BAND: f32 = 0.3;
// Least light of a cell, in gamma space: dark caves stay faintly visible.
const LIGHT_FLOOR: f32 = 0.05;
// Water fog at full daylight, in sRGB, the share of it left at night, and the distance in
// blocks at which it covers all.
const WATER_FOG = vec3(0.05, 0.15, 0.45);
const WATER_NIGHT: f32 = 0.24;
const WATER_FOG_REACH: f32 = 16.0;
// Share of the fog's end distance where the air fog starts.
const FOG_START: f32 = 0.9;

// The classic brightness of light level `level` (0..1): l / (4 − 3l).
fn light_curve(level: f32) -> f32 {
    return level / (4.0 - 3.0 * level);
}

// Gamma-space light of a cell with sky and block light levels `sky` and `block` (0..1),
// with the sky's light scaled by `sky_factor`: slightly cool sky light plus warm block
// light, at least the floor and at most white.
fn lightmap(sky: f32, block: f32, sky_factor: f32) -> vec3<f32> {
    let s = light_curve(sky) * sky_factor;
    let b = light_curve(block);
    let sky_light = vec3(0.95 * s, 0.97 * s, s);
    let block_light = vec3(b, b * ((b * 0.6 + 0.4) * 0.6 + 0.4), b * (b * b * 0.6 + 0.4));
    return clamp(sky_light + block_light, vec3(LIGHT_FLOOR), vec3(1.0));
}

// The classic shade of a face along `normal`: 1 up, 0.8 south and north, 0.6 east and
// west, 0.5 down, blended by the squared components for tilted faces.
fn face_shade(normal: vec3<f32>) -> f32 {
    let n = normalize(normal);
    let weights = n * n;
    let vertical = select(0.5, 1.0, n.y > 0.0);
    return weights.x * 0.6 + weights.y * vertical + weights.z * 0.8;
}

// Linear light a face multiplies its texture by: the cell's light times `shade`, both in
// gamma space.
fn classic_light(sky: f32, block: f32, sky_factor: f32, shade: f32) -> vec3<f32> {
    return srgb_to_linear(lightmap(sky, block, sky_factor) * shade);
}

// The classic sky's brightness for the sun toward `to_sun`, from the sun's height as the
// classic game dims its sky.
fn sky_brightness(to_sun: vec3<f32>) -> f32 {
    return saturate(to_sun.y * 2.0 + 0.5);
}

// Linear water fog color for the sun toward `to_sun`: dimming with the sky, down to the
// night's share. The fogged terrain and the open water around it share it.
fn water_fog_color(to_sun: vec3<f32>) -> vec3<f32> {
    return srgb_to_linear(WATER_FOG * max(sky_brightness(to_sun), WATER_NIGHT));
}

// Linear sky color along `dir` with the sun toward `to_sun`: the horizon color rising into
// the zenith color, dimmed by the sun's height as the classic game dims its sky, with the
// warm sunset band on the sun's side of the horizon.
fn classic_sky_color(dir: vec3<f32>, to_sun: vec3<f32>) -> vec3<f32> {
    let d = normalize(dir);
    let brightness = max(sky_brightness(to_sun), NIGHT_SKY);
    var color = mix(HORIZON, ZENITH, sqrt(saturate(d.y))) * brightness;
    let flat_dir = length(d.xz);
    let flat_sun = length(to_sun.xz);
    if flat_dir > 1e-4 && flat_sun > 1e-4 {
        let side = max(dot(d.xz / flat_dir, to_sun.xz / flat_sun), 0.0);
        let band = smoothstep(SUNSET_HEIGHT, 0.0, abs(to_sun.y)) * side * side
            * saturate(1.0 - max(d.y, 0.0) / SUNSET_BAND);
        color = mix(color, SUNSET, band);
    }
    return srgb_to_linear(color);
}

// Fogs the linear `color` of a surface `ray` away from the eye: under water into the water
// fog over `WATER_FOG_REACH` blocks; in the air a linear fade into the sky just above the
// horizon between `FOG_START` of the fog's end and its end, by horizontal distance, so the
// loaded world's edge melts into the sky.
fn classic_fog(color: vec3<f32>, ray: vec3<f32>, to_sun: vec3<f32>, fog: TerrainFog) -> vec3<f32> {
    if fog.underwater > 0.5 {
        return mix(color, water_fog_color(to_sun), saturate(length(ray) / WATER_FOG_REACH));
    }
    let start = FOG_START * fog.border_end;
    let share = saturate((length(ray.xz) - start) / max(fog.border_end - start, 1e-3));
    let air = classic_sky_color(vec3(ray.x, max(ray.y, 0.0), ray.z), to_sun);
    return mix(color, air, share);
}
