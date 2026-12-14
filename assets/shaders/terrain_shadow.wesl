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
    for (var i = 0u; i < 15u; i++) {
        let pos = point.xz + travel * direction;
        let to_eye = pos - view.world_position.xz;
        let ray_y = point.y + slope * travel;
        if ray_y > 3670.0 || travel > 1250.0 || dot(to_eye, to_eye) >= fog.border_end * fog.border_end {
            break;
        }
        let sample = relief(pos);
        let softness = 1.8 + travel * 0.022;
        let canopy = sample.y * (1.0 - smoothstep(60.0, 280.0, travel)) * distant;
        let block = sample.x + canopy;
        let occlusion = smoothstep(-softness, softness, block - ray_y - 2.25);
        visibility = min(visibility, 1.0 - occlusion);
        if visibility < 0.02 {
            break;
        }
        travel *= 1.46;
    }
    return visibility;
}
