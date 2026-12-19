// Rolling relief and canopy map, four blocks per texel. Each tile replaces a
// disjoint rectangle and an eviction invalidates the alpha channel.
import bevy_pbr::render::mesh_view_bindings::view;
import super::voxel_fog::fog;

@group(constants::MATERIAL_BIND_GROUP) @binding(118)
var terrain_height: texture_2d<f32>;

@group(constants::MATERIAL_BIND_GROUP) @binding(119)
var height_sampler: sampler;

// Only the cutout material tracks a live bound for the near shadow march.
@if(VOXEL_FOLIAGE && !VOXEL_PLANT && !VOXEL_CLASSIC)
@group(constants::MATERIAL_BIND_GROUP) @binding(133)
var<uniform> cutout_peak: i32;

// Decode after filtering. The weighted sum is linear across byte boundaries.
// Discard partial coverage to avoid ghost peaks along unloaded edges.
fn sample_relief(uv: vec2<f32>) -> vec2<f32> {
    let sample = textureSampleLevel(terrain_height, height_sampler, uv, 0.0);
    let altitude = dot(sample.rg, vec2(255.0, 65280.0)) - 256.0;
    return select(vec2(-512.0, 0.0), vec2(altitude, sample.b * 255.0), sample.a > 0.999);
}

// Direct lookups use the same four-block grid as the ray march.
fn relief(point: vec2<f32>) -> vec2<f32> {
    let size = vec2<f32>(textureDimensions(terrain_height));
    return sample_relief((point * 0.25 + 0.5) / size);
}

// Centered differences give both meshes the same large-scale slope at the cut.
fn relief_normal(point: vec2<f32>, step: f32) -> vec3<f32> {
    let dx = vec2(step, 0.0);
    let dz = vec2(0.0, step);
    let x = relief(point - dx).x - relief(point + dx).x;
    let z = relief(point - dz).x - relief(point + dz).x;
    return normalize(vec3(x, 2.0 * step, z));
}

// Keep cutoff and falloff identical across full and border-clipped rays.
const HORIZON_START: f32 = 5.5;
const GROWTH: f32 = 1.46;
const MAX_TRAVEL: f32 = 1250.0;
// The world top (1024) plus the former 87-block margin; rays above it cannot hit terrain.
const MAX_ALTITUDE: f32 = 1111.0;
const CUTOFF: f32 = 0.02;
const BASE_SOFTNESS: f32 = 1.8;
const SPREAD: f32 = 0.022;

// Three adjacent taps share an instruction group. Bounded rays pass their
// valid prefix; fixed interior groups can fold all penumbra and canopy weights.
fn shadow_group(point: vec3<f32>, ray: vec3<f32>, d: vec3<f32>, distant: f32, outside: vec3<bool>) -> f32 {
    let a = sample_relief(point.xz + d.x * ray.xz);
    let b = sample_relief(point.xz + d.y * ray.xz);
    let c = sample_relief(point.xz + d.z * ray.xz);
    let softness = BASE_SOFTNESS + d * SPREAD;
    let canopy = vec3(a.y, b.y, c.y) * (1.0 - smoothstep(vec3(60.0), vec3(280.0), d)) * distant;
    let heights = point.y + d * ray.y;
    let blocks = vec3(a.x, b.x, c.x) + canopy;
    let clear = 1.0 - smoothstep(-softness, softness, blocks - heights - 2.25);
    // Stop at the first solid sample; later ones cannot reduce its soft edge.
    let pair = select(min(clear.x, clear.y), clear.x, outside.y || clear.x < CUTOFF);
    return select(min(pair, clear.z), pair, outside.y || outside.z || pair < CUTOFF);
}

// March toward the active sun or moon with increasing step length. The near
// cascades handle fine silhouettes, so only distant blockers are consulted
// inside them. A finite penumbra softens the coarse sampling of high ridges.
fn terrain_visibility(
    point: vec3<f32>, sun: vec3<f32>, distant: f32,
    @if(DISTANT_TERRAIN) peak: f32,
) -> f32 {
    if sun.y <= 0.001 || fog.border_end < 500.0 || fog.border_end > 4096.0 {
        return 1.0;
    }
    let horizontal = max(length(sun.xz), 0.001);
    let direction = sun.xz / horizontal;
    let slope = sun.y / horizontal;
    var visibility = 1.0;
    var travel = mix(70.0, HORIZON_START, distant);
    // Convert the intercept and gradient once per ray instead of once per tap.
    let size = vec2<f32>(textureDimensions(terrain_height));
    let uv = (point.xz * 0.25 + 0.5) / size;
    let du = direction * (0.25 / size);
    let origin = vec3(uv.x, point.y, uv.y);
    let ray = vec3(du.x, slope, du.y);
    // Distant ground always starts at 5.5. If even the last tap stays
    // inside the map and below the sky, all fifteen taps are in range.
    @if(DISTANT_TERRAIN) {
        const band0 = vec3(HORIZON_START, HORIZON_START * GROWTH, HORIZON_START * GROWTH * GROWTH);
        const band1 = band0 * GROWTH * GROWTH * GROWTH;
        const band2 = band1 * GROWTH * GROWTH * GROWTH;
        const band3 = band2 * GROWTH * GROWTH * GROWTH;
        const band4 = band3 * GROWTH * GROWTH * GROWTH;
        const full = vec3(false);
        // A segment whose endpoints are both inside the circular map
        // cannot be clipped in the middle, even when it crosses the eye.
        let start = point.xz - view.world_position.xz;
        let last = start + direction * band4.z;
        if distant == 1.0 && band4.z <= MAX_TRAVEL
            && max(dot(start, start), dot(last, last)) < (fog.border_end - 1.0) * (fog.border_end - 1.0)
            && point.y + slope * band4.z < MAX_ALTITUDE {
            visibility = shadow_group(origin, ray, band0, 1.0, full);
            if visibility < CUTOFF { return visibility; }
            visibility = min(visibility, shadow_group(origin, ray, band1, 1.0, full));
            if visibility < CUTOFF { return visibility; }
            visibility = min(visibility, shadow_group(origin, ray, band2, 1.0, full));
            if visibility < CUTOFF { return visibility; }
            // The ray only rises. Beyond the tallest loaded canopy plus the
            // widest penumbra, no remaining texel can shadow this point.
            let ceiling = peak + BASE_SOFTNESS + MAX_TRAVEL * SPREAD;
            if point.y + slope * band3.x > ceiling { return visibility; }
            if point.y + slope * band3.y > ceiling {
                // A splat folds to a single read when only one tap remains.
                return min(visibility, shadow_group(origin, ray, vec3(band3.x), 1.0, full));
            }
            visibility = min(visibility, shadow_group(origin, ray, band3, 1.0, full));
            if visibility < CUTOFF || point.y + slope * band4.x > ceiling { return visibility; }
            return min(visibility, shadow_group(origin, ray, band4, 1.0, full));
        }
    }
    const RAY_SAMPLES = 15u;
    let radius_squared = fog.border_end * fog.border_end;
    for (var i = 0u; i < RAY_SAMPLES; i += 3u) {
        @if(VOXEL_FOLIAGE && !VOXEL_PLANT && !VOXEL_CLASSIC) {
            // Unlike ground rays, nearby rays start as far out as 70 blocks.
            // Skip entire remaining groups only above the widest possible penumbra.
            if point.y + slope * travel > f32(cutout_peak) + BASE_SOFTNESS + MAX_TRAVEL * SPREAD {
                break;
            }
        }
        let second = travel * GROWTH;
        let distances = vec3(travel, second, second * GROWTH);
        let heights = point.y + slope * distances;
        let p0 = point.xz + distances.x * direction;
        let p1 = point.xz + distances.y * direction;
        let p2 = point.xz + distances.z * direction;
        let r0 = p0 - view.world_position.xz;
        let r1 = p1 - view.world_position.xz;
        let r2 = p2 - view.world_position.xz;
        let range_sq = vec3(dot(r0, r0), dot(r1, r1), dot(r2, r2));
        let outside = (distances > vec3(MAX_TRAVEL)) | (heights > vec3(MAX_ALTITUDE))
            | (range_sq >= vec3(radius_squared));
        if outside.x {
            break;
        }
        visibility = min(visibility, shadow_group(origin, ray, distances, distant, outside));
        if any(outside) || visibility < CUTOFF {
            break;
        }
        travel = distances.z * GROWTH;
    }
    return visibility;
}
