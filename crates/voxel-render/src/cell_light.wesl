// Ratio of a view's `exposure` to the exposure at EV 13, where the voxel light terms were tuned.
// Light the voxel shaders add outside Bevy's PBR, which already includes the exposure, scales
// by it so the whole scene brightens and darkens together.
fn relative_exposure(exposure: f32) -> f32 {
    return exposure * INVERSE_EV13_EXPOSURE;
}

// The reciprocal of Bevy's exposure 1 / (1.2 × 2^EV100) at EV 13, the base EV that
// `EyeAdaptation::BASE_EV` names on the Rust side; keep the two in step.
const INVERSE_EV13_EXPOSURE: f32 = 9830.4;

// The warm color block light lights cells with, before its level.
const LAMP_COLOR = vec3(1.0, 0.73, 0.40);

// Dim blue light left where no sky light reaches, at the default cave brightness and EV 13:
// Complementary's cave light at its middle setting.
const CAVE_LIGHT = vec3(0.45, 0.475, 0.6) * 0.027;

// Share of block light the open daytime sky takes away, as torches pale in sunlight.
const LAMP_DAYLIGHT_DIM: f32 = 0.5;

// How a cell's sky light level shares out its light.
struct LightShares {
    // Share of the ambient light (the sky's environment light and the night's ambient).
    ambient: f32,
    // Share of direct sunlight that the shadow map lets through: all of it under some sky
    // light inside the shadow cascades, fading to sky⁸ past them.
    direct: f32,
    // Share of `CAVE_LIGHT`: where the ambient light fades, scaled by the cave brightness.
    cave: f32,
}

// Blocks before the last shadow cascade's far bound over which shadows hand over to sky light.
const CASCADE_FADE: f32 = 16.0;

// How far (0..1) a point at view depth `depth` lies past shadow cascades reaching `far`: 0
// inside them, rising over the last `CASCADE_FADE` blocks to 1 past them.
fn past_cascades(depth: f32, far: f32) -> f32 {
    return saturate((depth - (far - CASCADE_FADE)) / CASCADE_FADE);
}

// The shares of a cell with sky light `sky` (0..1). `beyond` (0..1) is how far the point
// lies past the shadow cascades, 1 when the sun casts no shadows; `cave` is the cave
// brightness option. Sky light under four levels keeps the sun out, so gaps in the shadow
// map, or none at all, cannot light deep caves.
fn light_shares(sky: f32, beyond: f32, cave: f32) -> LightShares {
    let ambient = smoothstep(0.0, 1.0, sky);
    let sky2 = sky * sky;
    let sky4 = sky2 * sky2;
    let direct = saturate(sky * 4.0) * mix(1.0, sky4 * sky4, beyond);
    return LightShares(ambient, direct, (1.0 - ambient) * cave);
}

// Share of block light left under sky light `sky` while `daylight` (0..1) of the day's light
// is up: block light pales under the open daytime sky.
fn lamp_dim(sky: f32, daylight: f32) -> f32 {
    return 1.0 - LAMP_DAYLIGHT_DIM * sky * sky * daylight;
}

// Adds the cave light and the colored block light `lamp` to the light `lit` a surface of
// `albedo` already took from the sun and sky through its `shares`. Both added terms are
// scaled by `exposure_scale` from `relative_exposure`, like other light outside Bevy's PBR.
fn illuminate_cell(lit: vec3<f32>, albedo: vec3<f32>, shares: LightShares, lamp: vec3<f32>, exposure_scale: f32) -> vec3<f32> {
    return lit + albedo * (CAVE_LIGHT * shares.cave + lamp) * exposure_scale;
}
