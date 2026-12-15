// Rolling relief and canopy map, four blocks per texel. Each tile replaces a
// disjoint rectangle and an eviction invalidates the alpha channel.
import bevy_pbr::render::mesh_view_bindings::view;
import super::voxel_fog::fog;

@group(constants::MATERIAL_BIND_GROUP) @binding(118)
var terrain_height: texture_2d<f32>;

@group(constants::MATERIAL_BIND_GROUP) @binding(119)
var height_sampler: sampler;

// Decode after filtering. The weighted sum is linear across byte boundaries.
// Discard partial coverage to avoid ghost peaks along unloaded edges.
fn relief(point: vec2<f32>) -> vec2<f32> {
    let size = vec2<f32>(textureDimensions(terrain_height));
    let uv = (point * 0.25 + 0.5) / size;
    let sample = textureSampleLevel(terrain_height, height_sampler, uv, 0.0);
    let altitude = dot(sample.rg, vec2(255.0, 65280.0)) - 256.0;
    return select(vec2(-512.0, 0.0), vec2(altitude, sample.b * 255.0), sample.a > 0.999);
}

// March toward the active sun or moon with increasing step length. The near
// cascades handle fine silhouettes, so only distant blockers are consulted
// inside them. A finite penumbra softens the coarse sampling of high ridges.
fn terrain_visibility(point: vec3<f32>, sun: vec3<f32>, distant: f32) -> f32 {
    if sun.y <= 0.001 || fog.border_end < 500.0 || fog.border_end > 4096.0 {
        return 1.0;
    }
    let horizontal = max(length(sun.xz), 0.001);
    let direction = sun.xz / horizontal;
    let slope = sun.y / horizontal;
    var visibility = 1.0;
    var travel = mix(70.0, 5.5, distant);
    // Process adjacent distances together to let independent relief reads overlap.
    // Keep the same geometric progression, including signed world coordinates.
    const RAY_SAMPLES = 15u;
    const GROWTH = 1.46;
    const MAX_TRAVEL = 1250.0;
    const MAX_ALTITUDE = 3670.0;
    const CUTOFF = 0.02;
    let radius_squared = fog.border_end * fog.border_end;
    for (var i = 0u; i < RAY_SAMPLES; i += 3u) {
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
        let a = relief(p0);
        let b = relief(p1);
        let c = relief(p2);
        let softness = 1.8 + distances * 0.022;
        let canopy = vec3(a.y, b.y, c.y)
            * (1.0 - smoothstep(vec3(60.0), vec3(280.0), distances)) * distant;
        let blocks = vec3(a.x, b.x, c.x) + canopy;
        let clear = 1.0 - smoothstep(-softness, softness, blocks - heights - 2.25);
        // Only include the valid prefix, stopping at the first opaque sample
        // so later heights cannot leak through a near blocker or across the fog border.
        let stop = outside | (clear < vec3(CUTOFF));
        visibility = min(visibility, clear.x);
        visibility = min(visibility, select(clear.y, 1.0, outside.y || stop.x));
        visibility = min(visibility, select(clear.z, 1.0, outside.z || stop.x || stop.y));
        if any(stop) {
            break;
        }
        travel = distances.z * GROWTH;
    }
    return visibility;
}
