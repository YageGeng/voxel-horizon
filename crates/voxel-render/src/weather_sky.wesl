// Shared, periodic world-space field for cloud cover, its projection and
// reflections. The field repeats every 16,384 blocks to keep shader arithmetic local.
import super::water_optics::sky_light;
import bevy_pbr::render::mesh_view_bindings::view;

const CLOUD_PERIOD: f32 = 16384.0;
const CLOUD_BASE = 576.0;
const CLOUD_REACH = 6600.0;
// WeatherGrid::REACH is the shortest usable distance to the last forecast center.
const FORECAST_REACH = 2304.0;
const INV_TAU = 0.15915494309189535;
// Begin the distant curtain beyond the foreground precipitation and local haze.
const RAIN_NEAR = 48.0;
const CLOUD_DEPTH = 104.0;
const CLOUD_SHEAR = vec2(0.72, 0.29);

// WeatherMap places the X/Z axes at the exact cell centers and the two
// temporal endpoints at depths 0.25 and 0.75 of this linearly filtered volume.
struct ForecastWindow {
    // World center, time coordinate and reciprocal width (zero for a preset).
    coords: vec4<f32>,
    // Recenter margin and fade radius, maximum cloud and rain across the two planes.
    limits: vec4<f32>,
}

@group(constants::MATERIAL_BIND_GROUP) @binding(121)
var forecast: texture_3d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(122)
var forecast_sampler: sampler;
@group(constants::MATERIAL_BIND_GROUP) @binding(123)
var<storage, read> window: ForecastWindow;
@group(constants::MATERIAL_BIND_GROUP) @binding(124)
var lattice: texture_2d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(125)
var lattice_sampler: sampler;
// RainTable's two rows wrap at the same azimuth, so reuse the lattice sampler.
@group(constants::MATERIAL_BIND_GROUP) @binding(130)
var rain_table: texture_2d<f32>;

// Fade by eye distance so swapping grids does not move the fade by a whole
// cell. Only a delayed or off-center window needs the second, absolute guard.
fn weather_at(xz: vec2<f32>) -> vec4<f32> {
    if window.coords.w == 0.0 {
        return sky_light.air;
    }
    let offset = xz - window.coords.xy;
    let edge = max(abs(offset.x), abs(offset.y)) - window.limits.x;
    let radius = max(distance(xz, view.world_position.xz), edge);
    // Shallow rays often hit the deck well past the last forecast column.
    if radius >= window.limits.y {
        return sky_light.air;
    }
    let fade = smoothstep(window.limits.y * 0.75, window.limits.y, radius);
    let uvw = vec3(0.5 + offset * window.coords.w, window.coords.z);
    let sample = textureSampleLevel(forecast, forecast_sampler, uvw, 0.0);
    return mix(sample, sky_light.air, fade);
}

// Undo the eye's wind offset before applying the wind at the sampled column.
// Both observers then see the same pressure-field phase at a given world tick.
fn cloud_drift(wind: vec2<f32>) -> vec2<f32> {
    return sky_light.drift.xy + (sky_light.air.xy - wind) * 0.65;
}

// Smooth the fractional coordinates before hardware bilinear filtering.
// Each mip stores its own repeating lattice, including west of the origin.
fn cloud_noise(point: vec2<f32>, cells: u32) -> f32 {
    let p = fract(point * (1.0 / CLOUD_PERIOD)) * f32(cells);
    let f = fract(p);
    let t = f * f * (3.0 - 2.0 * f);
    let uv = (floor(p) + t + 0.5) / f32(cells);
    return textureSampleLevel(lattice, lattice_sampler, uv, log2(1024.0 / f32(cells))).r;
}

// The projected shadow and the visible deck share the same wind-sheared
// silhouette. Keep a low, continuous base over the core of a shower.
fn cloud_bank(p: vec2<f32>, air: vec4<f32>, advect_edges: bool) -> f32 {
    let edge = p.yx + 431.0;
    var detail: f32;
    if advect_edges {
        // Cross-fade two advected edges only on the detailed sky ray.
        let phase = sky_light.beam.w * INV_TAU;
        let flow = clamp(air.yx, vec2(-32.0), vec2(32.0)) * 8.0;
        let start = edge - flow * phase;
        detail = mix(cloud_noise(start, 64u), cloud_noise(start + flow, 64u), smoothstep(0.0, 1.0, phase));
    } else {
        // Shadows and reflections follow the continuous cloud drift without a phase reset.
        detail = cloud_noise(edge, 64u);
    }
    let shape = 0.68 * cloud_noise(p, 32u) + 0.32 * detail;
    // A rainy cell can have moderate cover even at its wettest point. Close
    // the largest noise holes there without flattening the outline of the bank.
    let base = 0.37 * smoothstep(0.0, 0.55, air.w) - 0.19 + (shape - 0.5) * 0.16;
    return max(shape - (0.78 - 0.61 * air.z), base);
}

// Trace the direction to the sun, rather than looking directly above the block.
fn cloud_shadow(point: vec3<f32>, to_sun: vec3<f32>) -> f32 {
    if max(window.limits.z, sky_light.air.z) < 0.001 || to_sun.y <= 0.0 || point.y >= CLOUD_BASE + CLOUD_DEPTH {
        return 1.0;
    }
    let height = CLOUD_DEPTH * 0.38;
    let travel = max(0.0, (CLOUD_BASE + height - point.y) / max(0.08, to_sun.y));
    let projected = point.xz + travel * to_sun.xz;
    let air = weather_at(projected);
    // Do not evaluate the noise octaves in clear cells of a partly cloudy window.
    if air.z < 0.001 {
        return 1.0;
    }
    let p = projected + CLOUD_SHEAR * height + cloud_drift(air.xy);
    let weight = smoothstep(-0.075, 0.12, cloud_bank(p, air, false)) * smoothstep(0.0, 0.1, air.z);
    // Attenuation at the camera has already dimmed the directional light in a storm.
    let density = (0.64 + 0.24 * air.w) * (1.0 - 0.7 * sky_light.air.w);
    let below = 1.0 - smoothstep(CLOUD_BASE + height, CLOUD_BASE + CLOUD_DEPTH, point.y);
    return 1.0 - weight * density * below * smoothstep(0.0, 0.08, to_sun.y);
}

// Storm haze fades to the same radiance in the sky, fog and reflected horizon.
fn rain_light(wet: f32) -> vec3<f32> {
    let dusk = mix(vec3(0.018, 0.028, 0.062), vec3(0.33, 0.42, 0.53), sky_light.daylight);
    return dusk * (1.0 - 0.54 * wet) + vec3(0.89, 0.95, 1.12) * sky_light.flash;
}

// Integrate only the extra rain beyond the observer's existing local haze.
// A border fragment tends to the same ray as the sky and the void skirt.
fn distant_rain(ray: vec3<f32>, horizontal: f32, border: f32) -> vec4<f32> {
    // Ordinary nearby surfaces never reach the curtain. A border or sky ray
    // can still see the full forecast, even when its direction has unit length.
    if window.limits.w <= sky_light.air.w || horizontal < 0.00001
        || (horizontal <= RAIN_NEAR && border == 0.0) {
        return vec4(0.0);
    }
    let eye = view.world_position;
    let slope = ray / horizontal;
    var start = RAIN_NEAR;
    var stop = mix(min(horizontal, window.limits.y), window.limits.y, border);
    // Overlap the dense part of the bank (one third of the layer up) so a
    // near-horizontal view never sees a bright slit above the falling rain.
    let rise = CLOUD_BASE + CLOUD_DEPTH * 0.34 - eye.y;
    if slope.y > 0.0 {
        stop = min(stop, rise / slope.y);
    } else if rise < 0.0 {
        start = max(start, rise / min(slope.y, -0.00001));
    }
    if stop <= start {
        return vec4(0.0);
    }
    // Only the visible interval varies with elevation and foreground depth.
    // Filter fixed weights across neighboring azimuths, including the wrap at zero.
    let u = atan2(ray.z, ray.x) * INV_TAU;
    let weights = textureSampleLevel(rain_table, lattice_sampler, vec2(u, 0.25), 0.0);
    let stride = window.limits.y * 0.2;
    let end = stop / stride;
    let begin = start / stride;
    let bands = vec4(0.0, 1.0, 2.0, 3.0);
    let clipped = saturate(vec4(end) - bands) - saturate(vec4(begin) - bands);
    var mass = dot(weights, clipped);
    // Dry foreground rays never need the last weight or the streak moments.
    if mass <= 0.0001 && end <= 4.0 {
        return vec4(0.0);
    }
    let moments = textureSampleLevel(rain_table, lattice_sampler, vec2(u, 0.75), 0.0);
    mass += moments.w * (saturate(end - 4.0) - saturate(begin - 4.0));
    if mass <= 0.0001 {
        return vec4(0.0);
    }
    let total = dot(weights, vec4(1.0)) + moments.w;
    let center = eye + slope * (moments.z / total);
    let wind = moments.xy / total;
    // Only the part below the deck resolves into streaks. A ray above the
    // wet centroid can still cross diffuse drizzle closer to the camera.
    let under = 1.0 - smoothstep(CLOUD_BASE - 12.0, CLOUD_BASE + 22.0, center.y);
    // Inside the bank, the near drizzle no longer sits between the viewer
    // and the deck. Fade it before the sight line becomes parallel to the base.
    let drizzle = 0.38 * smoothstep(0.0, 16.0, CLOUD_BASE - eye.y);
    let fall = clamp((CLOUD_BASE - center.y) * 0.012, 0.0, 5.0);
    let p = center.xz + cloud_drift(wind) - wind * fall;
    let streaks = (0.64 * cloud_noise(p, 128u) + 0.36 * cloud_noise(p, 1024u) - 0.5) * under;
    let depth = stride * mass * (0.0044 + 0.0031 * streaks) * mix(drizzle, 1.0, under);
    let shade = rain_light(0.82) * (1.0 - 0.21 * streaks);
    return vec4(shade, 1.0 - exp(-depth));
}

// Integrate a finite illuminated layer, front to back. Shadowed bottoms stay
// blue-gray, and the sun warms the thin, wind-sheared edges near the horizon.
fn cloud_layer(direction: vec3<f32>, sun: vec3<f32>, budget: u32, phase: f32, surface: f32) -> vec4<f32> {
    let eye = view.world_position;
    let amount = sky_light.air.z;
    let peak = max(amount, window.limits.z);
    // Overcast reduces the classic sky factor even at noon. Use the actual
    // solar twilight fraction so a dark deck cannot light a false sunset.
    let night = 1.0 - sky_light.daylight;
    if peak < 0.001 && sky_light.flash <= 0.0 && night < 0.001 {
        return vec4(0.0);
    }
    let wet = sky_light.air.w;
    let horizon = 1.0 - smoothstep(0.0, 0.24, abs(direction.y));
    let haze = (0.22 + 0.66 * horizon) * wet + 0.14 * amount * horizon;
    // Retain a cool horizon on moonless nights. Low sunlight scatters
    // through a longer path toward the solar azimuth during both twilights.
    let twilight = 4.0 * night * (1.0 - night);
    let toward = pow(saturate(dot(sun, direction)), 4.0);
    let glow = (0.05 + 0.14 * horizon) * night + (0.17 + 0.3 * toward) * twilight;
    // A positive surface distance means the background is already fogged.
    let sky_veil = min(0.98, haze + sky_light.flash * 0.43 + glow);
    let veil = select(sky_veil, 0.0, surface > 0.0);
    let starlight = mix(vec3(0.016, 0.027, 0.074), vec3(0.026, 0.057, 0.104), horizon);
    let copper = mix(vec3(0.074, 0.083, 0.174), vec3(1.33, 0.37, 0.069), toward * (0.2 + 0.8 * horizon));
    let sky_glow = mix(starlight, copper, twilight);
    let airlight = mix(rain_light(wet), sky_glow, glow / max(sky_veil, 0.001));
    if peak < 0.001 {
        return vec4(airlight, veil);
    }
    // Keep intersections on the actual ray. A large minimum slope forces
    // shallow rays into the deck and produces a hard band on high peaks.
    let dy = select(max(direction.y, 0.00001), min(direction.y, -0.00001), direction.y < 0.0);
    let lower = (CLOUD_BASE - eye.y) / dy;
    let upper = (CLOUD_BASE + CLOUD_DEPTH - eye.y) / dy;
    let start = max(0.0, min(lower, upper));
    // Concentrate the samples within forecast range before reaching the
    // deck. A grazing ray just below it can already span several kilometers.
    let crossing = smoothstep(CLOUD_BASE - 96.0, CLOUD_BASE - 24.0, eye.y)
        * (1.0 - smoothstep(CLOUD_BASE + CLOUD_DEPTH, CLOUD_BASE + CLOUD_DEPTH + 48.0, eye.y));
    let reach = mix(CLOUD_REACH, FORECAST_REACH, crossing);
    let stop = min(select(reach, min(reach, surface), surface > 0.0), max(lower, upper));
    if start >= stop {
        return vec4(airlight, veil);
    }

    let step_len = (stop - start) / f32(max(budget, 1u));
    // Stagger long slant samples across neighboring pixels. Suppress
    // octaves whose cells are smaller than the separation along the ray.
    let offset = 0.5 + phase * smoothstep(12.0, 58.0, step_len);
    let medium = 1.0 - smoothstep(45.0, 122.0, step_len);
    let fine = 1.0 - smoothstep(23.0, 65.0, step_len);
    var color = vec3(0.0);
    var opacity = 0.0;
    let forward = pow(saturate(dot(direction, sun)), 9.0);
    let warmth = (1.0 - smoothstep(0.01, 0.42, sun.y)) * sky_light.daylight;
    let rim = mix(vec3(1.43, 1.48, 1.55), vec3(1.85, 0.86, 0.39), warmth);
    let direct = rim * (0.83 + forward * 0.95) * sky_light.daylight;
    // Interpolate weather across the deck instead of fetching every march
    // step. A shallow ray can straddle a whole wet cell between two dry ends,
    // so gradually introduce a midpoint on paths longer than one cell.
    let entry = weather_at(eye.xz + direction.xz * mix(start, stop, 0.12));
    let exit_air = weather_at(eye.xz + direction.xz * mix(start, stop, 0.78));
    let linear_mid = 0.5 * (entry + exit_air);
    var middle = linear_mid;
    if window.coords.w > 0.0 && stop - start > 512.0 {
        let probe = weather_at(eye.xz + direction.xz * mix(start, stop, 0.45));
        middle = mix(linear_mid, probe, smoothstep(512.0, 1024.0, stop - start));
    }
    let maximum = max(middle.zw, max(entry.zw, exit_air.zw));
    if maximum.x < 0.001 {
        return vec4(airlight, veil);
    }
    for (var i = 0u; i < budget; i++) {
        let ray = eye + (start + (f32(i) + offset) * step_len) * direction;
        let h = saturate((ray.y - CLOUD_BASE) / CLOUD_DEPTH);
        let along = (f32(i) + offset) / f32(budget);
        let u = saturate((along - 0.12) / 0.66);
        let air = mix(entry, exit_air, u) + (middle - linear_mid) * (1.0 - abs(2.0 * u - 1.0));
        let p = ray.xz + CLOUD_SHEAR * (ray.y - CLOUD_BASE) + cloud_drift(air.xy);
        var mass = cloud_bank(p, air, budget > 2u);
        if budget > 2u && medium > 0.0 {
            let detail = p + vec2(h * 24.0, 0.0);
            mass += (cloud_noise(detail, 256u) - 0.5) * (0.15 * medium);
            if budget > 6u && fine > 0.0 {
                mass += (cloud_noise(detail + h * 39.0, 512u) - 0.5) * (0.067 * fine);
            }
        }
        // Flat bases and round towers; dense cloud columns reach higher.
        let vertical = (h - 0.34) * (h - 0.34) * 1.07 + 0.135 * (1.0 - smoothstep(0.0, 0.14, h));
        let density = smoothstep(-0.07, 0.15, mass - vertical) * smoothstep(0.0, 0.045, air.z);
        let alpha = 1.0 - exp(-0.055 * density * step_len);
        let lighting = (1.0 - 0.63 * density) * (0.36 + 0.64 * h);
        // Rain darkens the local base without changing the lighting of clear banks.
        let scattered = rain_light(air.w) * (0.68 + 0.25 * h) + direct * lighting * (1.0 - air.w * 0.82);
        color += scattered * ((1.0 - opacity) * alpha);
        opacity += (1.0 - opacity) * alpha;
        if opacity > 0.985 {
            break;
        }
    }
    // Attenuate the far part of a long slant path before it turns into
    // horizontal streaks. Keep a view inside the cloud fully enveloped.
    let in_cloud = smoothstep(CLOUD_BASE - 24.0, CLOUD_BASE + 12.0, eye.y)
        * (1.0 - smoothstep(CLOUD_BASE + CLOUD_DEPTH - 18.0, CLOUD_BASE + CLOUD_DEPTH + 12.0, eye.y));
    // A nearby rain base can be almost level with a mountaintop observer.
    // Keep its underside visible down to the top of the rain curtain.
    let shower = smoothstep(0.04, 0.48, maximum.y) * (1.0 - smoothstep(1300.0, 2200.0, start));
    let grazing = mix(smoothstep(0.005, mix(0.12, 0.03, shower), abs(direction.y)), 1.0, in_cloud);
    let fade = (1.0 - smoothstep(1800.0, CLOUD_REACH, start)) * grazing;
    opacity *= fade;
    let cover = opacity + veil * (1.0 - opacity);
    // A clear bank beyond local rain is still viewed through that rain.
    // Attenuate it with the same veil that obscures the sky behind the bank.
    let veil_in_front = wet * (0.24 + 0.66 * horizon) * smoothstep(80.0, 650.0, start);
    let sky = mix(color * fade, airlight * opacity, mix(horizon * 0.52, 1.0, veil_in_front));
    return vec4((sky + airlight * (cover - opacity)) / max(0.001, cover), cover);
}

// Composite the rain in front of the sky using straight alpha.
fn cloud_view(direction: vec3<f32>, sun: vec3<f32>, budget: u32, phase: f32, surface: f32) -> vec4<f32> {
    let clouds = cloud_layer(direction, sun, budget, phase, surface);
    // Downward views composite clouds over the terrain's own rain instead.
    if surface > 0.0 || window.limits.w <= sky_light.air.w {
        return clouds;
    }
    let rain = distant_rain(direction, length(direction.xz), 1.0);
    let bank = clouds.a * (1.0 - rain.a);
    let cover = rain.a + bank;
    return vec4((rain.rgb * rain.a + clouds.rgb * bank) / max(cover, 0.0001), cover);
}
