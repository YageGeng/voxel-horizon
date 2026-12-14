// Shared, periodic world-space field for cloud cover, its projection and
// reflections. The field repeats every 16,384 blocks to keep shader arithmetic local.
import super::water_optics::sky_light;

const CLOUD_PERIOD: f32 = 16384.0;
const CLOUD_BASE = 576.0;
const CLOUD_DEPTH = 104.0;

// Hash four corners together. Wrapping before mixing makes the pressure-field
// translation continuous at its period boundary, including west of the origin.
fn cloud_noise(point: vec2<f32>, cells: u32) -> f32 {
    let p = fract(point * (1.0 / CLOUD_PERIOD)) * f32(cells);
    let f = fract(p);
    let t = f * f * (3.0 - 2.0 * f);
    let corner = vec2<u32>(p);
    let m = vec4<u32>(cells - 1u);
    let x = (vec4<u32>(corner.x) + vec4<u32>(0u, 1u, 0u, 1u)) & m;
    let z = (vec4<u32>(corner.y) + vec4<u32>(0u, 0u, 1u, 1u)) & m;
    var h = x * 1597334677u + z * 3812015801u + 78568133u;
    h = (h ^ (h >> vec4<u32>(16u))) * 2246822519u;
    h = (h ^ (h >> vec4<u32>(13u))) * 3266489917u;
    let v = vec4<f32>(h >> vec4<u32>(8u)) * (1.0 / 16777216.0);
    return mix(mix(v.x, v.y, t.x), mix(v.z, v.w, t.x), t.y);
}

// The coarser two scales also drive the cheaper surface shadow approximation.
fn cloud_bank(xz: vec2<f32>) -> f32 {
    let p = xz + sky_light.drift.xy;
    let shape = 0.68 * cloud_noise(p, 32u) + 0.32 * cloud_noise(p.yx + 431.0, 64u);
    return shape - (0.78 - 0.61 * sky_light.air.z);
}

// Trace the direction to the sun, rather than looking directly above the block.
fn cloud_shadow(point: vec3<f32>, to_sun: vec3<f32>) -> f32 {
    if sky_light.air.z < 0.008 || to_sun.y < 0.01 || point.y >= CLOUD_BASE + CLOUD_DEPTH {
        return 1.0;
    }
    let travel = max(0.0, (CLOUD_BASE + CLOUD_DEPTH * 0.43 - point.y) / max(0.08, to_sun.y));
    let weight = smoothstep(-0.08, 0.09, cloud_bank(point.xz + travel * to_sun.xz));
    let density = 0.5 * smoothstep(0.0, 0.12, sky_light.air.z) * (1.0 - 0.58 * sky_light.air.w);
    return 1.0 - weight * density;
}

// Storm haze fades to the same radiance in the sky, fog and reflected horizon.
fn rain_light() -> vec3<f32> {
    let dusk = mix(vec3(0.018, 0.028, 0.062), vec3(0.33, 0.42, 0.53), sky_light.daylight);
    return dusk * (1.0 - 0.54 * sky_light.air.w) + vec3(0.89, 0.95, 1.12) * sky_light.flash;
}

// Integrate a finite illuminated layer, front to back. Shadowed bottoms stay
// blue-gray, and the sun warms the thin, wind-sheared edges near the horizon.
fn cloud_ray(eye: vec3<f32>, direction: vec3<f32>, sun: vec3<f32>, budget: u32, phase: f32) -> vec4<f32> {
    let amount = sky_light.air.z;
    let night = saturate((1.0 - sky_light.sky_factor) / 0.76);
    if amount < 0.001 && sky_light.flash <= 0.0 && night < 0.001 {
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
    let veil = min(0.98, haze + sky_light.flash * 0.43 + glow);
    let starlight = mix(vec3(0.016, 0.027, 0.074), vec3(0.026, 0.057, 0.104), horizon);
    let copper = mix(vec3(0.074, 0.083, 0.174), vec3(1.33, 0.37, 0.069), toward * (0.2 + 0.8 * horizon));
    let sky_glow = mix(starlight, copper, twilight);
    let airlight = mix(rain_light(), sky_glow, glow / max(veil, 0.001));
    if amount < 0.001 {
        return vec4(airlight, veil);
    }
    // Keep intersections on the actual ray. A large minimum slope forces
    // shallow rays into the deck and produces a hard band on high peaks.
    let dy = select(max(direction.y, 0.00001), min(direction.y, -0.00001), direction.y < 0.0);
    let lower = (CLOUD_BASE - eye.y) / dy;
    let upper = (CLOUD_BASE + CLOUD_DEPTH - eye.y) / dy;
    let start = max(0.0, min(lower, upper));
    let stop = min(6600.0, max(lower, upper));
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
    let direct = rim * (0.83 + forward * 0.95) * sky_light.daylight * (1.0 - wet * 0.82);
    for (var i = 0u; i < budget; i++) {
        let ray = eye + (start + (f32(i) + offset) * step_len) * direction;
        let h = saturate((ray.y - CLOUD_BASE) / CLOUD_DEPTH);
        let p = ray.xz + vec2(0.72, 0.29) * (ray.y - CLOUD_BASE);
        var mass = cloud_bank(p);
        if budget > 2u && medium > 0.0 {
            let detail = p + sky_light.drift.xy + vec2(h * 24.0, 0.0);
            mass += (cloud_noise(detail, 256u) - 0.5) * (0.15 * medium);
            if budget > 6u && fine > 0.0 {
                mass += (cloud_noise(detail + h * 39.0, 512u) - 0.5) * (0.067 * fine);
            }
        }
        // Flat bases and round towers; dense cloud columns reach higher.
        let vertical = (h - 0.34) * (h - 0.34) * 1.07 + 0.135 * (1.0 - smoothstep(0.0, 0.14, h));
        let density = smoothstep(-0.07, 0.15, mass - vertical);
        let alpha = 1.0 - exp(-0.055 * density * step_len);
        let lighting = (1.0 - 0.63 * density) * (0.36 + 0.64 * h);
        let scattered = rain_light() * (0.68 + 0.25 * h) + direct * lighting;
        color += scattered * ((1.0 - opacity) * alpha);
        opacity += (1.0 - opacity) * alpha;
        if opacity > 0.985 {
            break;
        }
    }
    // Attenuate the far part of a long slant path before it turns into
    // horizontal streaks. Keep a view inside the cloud fully enveloped.
    let in_cloud = smoothstep(CLOUD_BASE - 12.0, CLOUD_BASE + 18.0, eye.y)
        * (1.0 - smoothstep(CLOUD_BASE + CLOUD_DEPTH - 18.0, CLOUD_BASE + CLOUD_DEPTH + 12.0, eye.y));
    let grazing = mix(smoothstep(0.005, 0.12, abs(direction.y)), 1.0, in_cloud);
    let fade = (1.0 - smoothstep(1800.0, 6600.0, start)) * grazing * smoothstep(0.0, 0.045, amount);
    opacity *= fade;
    let cover = opacity + veil * (1.0 - opacity);
    let sky = mix(color * fade, airlight * opacity, horizon * 0.52);
    return vec4((sky + airlight * (cover - opacity)) / max(0.001, cover), cover);
}
