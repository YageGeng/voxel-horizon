// Sampling of the tileable ripple normal map (`WaterNormals`), shared by the water surface
// material and the underwater caustics pass. Free of bindings: each pipeline binds the map
// where its own layout has room and passes it in. The map stores the x and z components of
// an upward unit normal as RG = 0.5 + 0.5·n and the height it derives from as B. Every read
// uses an explicit level, as callers sample under non-uniform control flow.

// Map repeats per block along the surface: one tile spans 12.5 blocks.
const RIPPLE_SCALE: f32 = 0.08;
// Map repeats per second the ripples drift by, at the middle scale.
const WIND: f32 = 0.04;
// Direction the ripples drift in, unit length.
const WIND_DIRECTION = vec2<f32>(0.8, 0.6);
// Overall tilt of the ripple normals.
const RIPPLE_STRENGTH: f32 = 0.12;
// The three ripple scales as (repeats relative to RIPPLE_SCALE, drift relative to WIND,
// weight): the middle scale, small ripples drifting back twice as fast, and broad swells
// drifting back at half speed. Opposite drifts keep the pattern from sliding as one sheet.
const RIPPLE_SCALES = array<vec3<f32>, 3>(
    vec3(1.0, 1.0, 1.0),
    vec3(4.0, -2.0, 0.45),
    vec3(0.25, -0.5, 1.2),
);
// Map repeats per block of the height pattern that breaks up the foam line.
const FOAM_SCALE: f32 = 0.5;
// The two caustic scales as (map repeats per block, drift relative to WIND); they drift
// against each other so their bright lines cross and shift.
const CAUSTIC_SCALES = array<vec2<f32>, 2>(vec2(0.10, 1.0), vec2(0.075, -1.0));
// Half-width, in texels, of the differences convergence takes: wide enough to skip the
// map's finest grain, which would speckle the caustics.
const CAUSTIC_SPAN: f32 = 3.0;
// Convergence of the two scales below which the surface focuses no visible light: only
// about the brightest eighth of the bed lights up, in thin lines.
const CAUSTIC_THRESHOLD: f32 = 0.6;
// Mean of the lit pattern over the map, measured from the generated map with
// `CAUSTIC_SPAN` and `CAUSTIC_THRESHOLD`; subtracting it keeps the light on the bed on
// average the same, as focusing only moves light around. Re-measure when the map changes.
const CAUSTIC_MEAN: f32 = 0.057;

// Drift of the ripples at `time` seconds, in map repeats at the middle scale.
fn wind(time: f32) -> vec2<f32> {
    return WIND_DIRECTION * (time * WIND);
}

// Normal of rippled water at `position` on an upward face with the flat normal `normal`,
// where one pixel spans `footprint` blocks of the surface, at `time` seconds. Each scale
// fades out as its texels shrink below two pixels, so distant water does not shimmer
// without a mip chain. The ripples tilt the face's own normal, so sloped flowing water
// keeps its slope.
fn water_ripples(
    normals: texture_2d<f32>,
    normals_sampler: sampler,
    position: vec3<f32>,
    normal: vec3<f32>,
    footprint: f32,
    time: f32,
    air: vec4<f32>,
) -> vec3<f32> {
    let breeze = air.xy / (length(air.xy) + 3.0);
    // Orient choppy waves along the wind without multiplying a changing speed
    // by absolute time, which would make ripples jump between forecasts.
    let p = position.xz * RIPPLE_SCALE;
    let drift = wind(time);
    // Blocks per texel at the middle scale.
    let texel = 1.0 / (f32(textureDimensions(normals).x) * RIPPLE_SCALE);
    var scales = RIPPLE_SCALES;
    var tilt = vec2(0.0);
    for (var i = 0u; i < 3u; i++) {
        let scale = scales[i];
        let fade = saturate(texel * 2.0 / (scale.x * footprint) - 1.0);
        let sample = textureSampleLevel(normals, normals_sampler, p * scale.x + drift * scale.y, 0.0);
        tilt += (sample.rg * 2.0 - 1.0) * (scale.z * fade);
    }
    let chop = length(breeze);
    let secondary = textureSampleLevel(normals, normals_sampler, p * 0.82 - drift.yx * 1.3, 0.0).rg * 2.0 - 1.0;
    tilt += breeze * dot(breeze, secondary) * 0.62;
    if air.w > 0.0 {
        let splashes = textureSampleLevel(normals, normals_sampler, p * 3.2 + vec2(1.0, -1.0) * drift * 3.4, 0.0);
        tilt += (splashes.rg * 2.0 - 1.0) * air.w * 1.3 * saturate(1.0 - footprint * 4.0);
    }
    tilt *= RIPPLE_STRENGTH * (1.0 + 0.48 * chop);
    return normalize(normal + vec3(tilt.x, 0.0, tilt.y));
}

// Height (0..1) of the foam pattern at block column `xz`.
fn foam_height(normals: texture_2d<f32>, normals_sampler: sampler, xz: vec2<f32>) -> f32 {
    return textureSampleLevel(normals, normals_sampler, xz * FOAM_SCALE, 0.0).b;
}

// Convergence of the map's normals at `uv`: positive where the surface focuses light below
// it, negative where it spreads it, from central differences `CAUSTIC_SPAN` texels wide.
fn convergence(normals: texture_2d<f32>, normals_sampler: sampler, uv: vec2<f32>) -> f32 {
    let e = CAUSTIC_SPAN / f32(textureDimensions(normals).x);
    let east = textureSampleLevel(normals, normals_sampler, uv + vec2(e, 0.0), 0.0).r;
    let west = textureSampleLevel(normals, normals_sampler, uv - vec2(e, 0.0), 0.0).r;
    let south = textureSampleLevel(normals, normals_sampler, uv + vec2(0.0, e), 0.0).g;
    let north = textureSampleLevel(normals, normals_sampler, uv - vec2(0.0, e), 0.0).g;
    // The stored components are 0.5 + 0.5·n, so differences of n are twice theirs.
    return -2.0 * ((east - west) + (south - north));
}

// Caustic pattern under the water surface point at block column `xz`, at `time` seconds:
// thin bright lines (up to about 0.94) where the ripples, at two drifting scales, focus
// sunlight, like Complementary Unbound's caustics, over a slight darkening elsewhere.
fn caustic_pattern(normals: texture_2d<f32>, normals_sampler: sampler, xz: vec2<f32>, time: f32) -> f32 {
    let drift = wind(time);
    var scales = CAUSTIC_SCALES;
    var focus = 0.0;
    for (var i = 0u; i < 2u; i++) {
        let scale = scales[i];
        focus += convergence(normals, normals_sampler, xz * scale.x + drift * scale.y);
    }
    let lit = saturate(focus - CAUSTIC_THRESHOLD);
    return lit * lit - CAUSTIC_MEAN;
}
