// A plant is a row of voxel grids shared by every placement of that variety.
// Rasterize the back of its box and trace to the first occupied cell. Sharing
// the hit between passes keeps uncovered pixels out of depth and shadow maps.
import bevy_pbr::render::{mesh_functions, mesh_view_bindings::view, view_transformations::position_world_to_clip};
import super::plant_layout::{PLANT_LEVELS, PLANT_ALIGN, PLANT_UNITS, PLANT_MAX_WIDTH, PLANT_SHEAR, PLANT_STEPS};
import voxel_render::water_optics::sky_light;
import super::foliage_wind::gust;
@if(!PREPASS_PIPELINE)
import voxel_render::voxel_biome::biome_color;

@group(constants::MATERIAL_BIND_GROUP) @binding(120)
var plant_atlas: texture_2d<f32>;

struct PlantInput {
    @builtin(instance_index) instance_index: u32,
    @location(0) data: vec2<u32>,
}

struct PlantVertex {
    @builtin(position) position: vec4<f32>,
    @location(0) @interpolate(perspective, centroid) cell: vec3<f32>,
    @if(PREPASS_PIPELINE && MOTION_VECTOR_PREPASS)
    @location(1) @interpolate(flat) root: vec3<f32>,
    @if(!PREPASS_PIPELINE)
    @location(1) @interpolate(flat) swatch: vec4<f32>,
    // Unit horizontal X axis, followed by wind displacement per block of height.
    @location(2) @interpolate(flat) axes: vec4<f32>,
    // Grid side, grid height, base texel and lowest occupied layer.
    @location(3) @interpolate(flat) grid: vec4<u32>,
    // Model row and packed light.
    @location(4) @interpolate(flat) data: vec2<u32>,
    @location(5) @interpolate(flat) instance_index: u32,
    // Occupied XZ bounds, in voxel coordinates, with an exclusive upper edge.
    @location(6) @interpolate(flat) bounds: vec4<f32>,
    @if(PREPASS_PIPELINE && MOTION_VECTOR_PREPASS)
    @location(7) @interpolate(flat) previous_root: vec3<f32>,
    @if(PREPASS_PIPELINE && MOTION_VECTOR_PREPASS)
    @location(8) @interpolate(flat) previous_shear: vec2<f32>,
    // Interpolate the exit point and precompute the inverse voxel pitch per box.
    @location(9) @interpolate(perspective, centroid) end: vec3<f32>,
    @location(10) @interpolate(flat) pitch: vec2<f32>,
}

// The ground stays fixed. A single shear per stem keeps the inverse ray linear.
fn plant_shear(root: vec3<f32>, strength: f32, velocity: vec2<f32>, phase: f32) -> vec2<f32> {
    let drift = gust(root.xz, velocity, phase, 0.018) * strength;
    return drift / max(1.0, length(drift) / PLANT_SHEAR);
}

// Decode the placement once per corner. Every view uses the same pose and LOD.
fn plant_vertex(input: PlantInput) -> PlantVertex {
    var v: PlantVertex;
    let bits = input.data.x;
    // All views share the streaming camera's grid and outer fade. Hash only
    // the cell, never a corner, so a specimen disappears as a whole.
    let tag = mesh_functions::get_tag(input.instance_index);
    let rank = input.data.y >> 24u;
    let lod = (tag & 7u) + u32(rank < ((tag >> 11u) & 255u));
    let draw = (((bits & 32767u) ^ rank) * 2654435761u) >> 24u;
    let model = input.data.y & 65535u;
    if draw < ((tag >> 3u) & 255u) || lod >= PLANT_LEVELS || model >= textureDimensions(plant_atlas).y {
        v.position = vec4(0.0, 0.0, -1.0, 1.0);
        return v;
    }
    let cell = vec3<f32>(vec3(bits, bits >> 10u, bits >> 5u) & vec3(31u));
    let root = vec4(cell + vec3(0.5, 0.0, 0.5), 1.0);
    let transform = mesh_functions::get_world_from_local(input.instance_index);
    let origin = mesh_functions::mesh_position_local_to_world(transform, root).xyz;
    v.instance_index = input.instance_index;
    v.data = vec2(model, (bits >> 18u) & 255u);
    // All fragments share the root column. Fetch the swatch at the box
    // corners, including for a wind-bent leaf crossing a biome boundary.
    // Classic mode uses the atlas' original pigment, including the fallback leaf colour.
    @if(!PREPASS_PIPELINE && !VOXEL_CLASSIC) {
        let tint = (input.data.y >> 20u) & 7u;
        if tint != 0u {
            v.swatch = biome_color(origin.xz, tint);
        }
    }
    let corner = bits >> 15u;
    let unit = vec3<f32>(vec3(corner, corner >> 1u, corner >> 2u) & vec3(1u));
    let right = array(vec2(1.0, 0.0), vec2(0.0, 1.0), vec2(-1.0, 0.0), vec2(0.0, -1.0))[(bits >> 26u) & 3u];
    let wind = f32((input.data.y >> 16u) & 15u) * 0.1;
    v.axes = vec4(right, plant_shear(origin, wind, sky_light.air.xy, sky_light.beam.w));
    @if(PREPASS_PIPELINE && MOTION_VECTOR_PREPASS) {
        v.root = origin;
        let previous = mesh_functions::get_previous_world_from_local(input.instance_index);
        v.previous_root = mesh_functions::mesh_position_local_to_world(previous, root).xyz;
        let last = sky_light.previous_wind;
        v.previous_shear = plant_shear(v.previous_root, wind, last.xy, last.w);
    }
    let header = textureLoad(plant_atlas, vec2<i32>(i32(lod), i32(v.data.x)), 0);
    let grid = vec4<u32>(round(header * 255.0));
    let descriptor = textureLoad(plant_atlas, vec2<i32>(i32(lod + PLANT_LEVELS), i32(model)), 0);
    let packed = vec4<u32>(round(descriptor * 255.0));
    v.grid = vec4(grid.xy, grid.z * PLANT_ALIGN, packed.w);
    v.bounds = vec4<f32>((packed.xxyy >> vec4(0u, 4u, 0u, 4u)) & vec4(15u));
    // Coarser occupied cells grow wider. Compensate for their projected
    // area without changing the height, tilt or ground contact of the plant.
    let extent = vec2(PLANT_MAX_WIDTH * descriptor.z, f32(grid.w) / PLANT_UNITS);
    v.pitch = vec2<f32>(grid.xy) / extent;
    let xz = mix(v.bounds.xy, v.bounds.zw, unit.xz);
    v.cell = vec3(xz.x, mix(f32(packed.w), f32(grid.y), unit.y), xz.y);
    let height = v.cell.y / v.pitch.y;
    let turn = mat2x2(right, vec2(-right.y, right.x));
    let offset = turn * (xz / v.pitch.x - extent.x * 0.5) + v.axes.zw * height;
    v.end = origin + vec3(offset.x, height, offset.y);
    v.position = position_world_to_clip(v.end);
    @if(UNCLIPPED_DEPTH_ORTHO_EMULATION)
    v.position.z = min(v.position.z, 1.0);
    return v;
}

struct PlantHit {
    position: vec3<f32>,
    normal: vec3<f32>,
    color: vec4<f32>,
    depth: f32,
    inverse_w: f32,
}

// Traverse the grid back from the exit plane. Clipping the entry point
// also handles an eye or near plane inside the proxy.
fn trace_plant(v: PlantVertex) -> PlantHit {
    let end = v.end;
    let orthographic = view.clip_from_view[3].w == 1.0;
    // Parameterize perspective intervals as a fraction of the eye-to-exit
    // segment. Neither direction normalization nor a second distance is needed.
    let ray = select(end - view.world_position, -view.world_from_view[2].xyz, orthographic);
    let turn = mat2x2(v.axes.xy, vec2(-v.axes.y, v.axes.x));
    let horizontal = transpose(turn) * (ray.xz - v.axes.zw * ray.y);
    let dir = vec3(horizontal.x, ray.y, horizontal.y) * v.pitch.xyx;
    let positive = dir > vec3(0.0);
    let stride = 1.0 / max(abs(dir), vec3(1e-7));
    let lo = vec3(v.bounds.x, f32(v.grid.w), v.bounds.y);
    let hi = vec3(v.bounds.z, f32(v.grid.y), v.bounds.w);
    let exit_cell = clamp(v.cell, lo, hi);
    let distances = select(hi - exit_cell, exit_cell - lo, positive) * stride;
    let spans = select(distances, vec3(1e7), abs(dir) < vec3(1e-7));
    var span = min(spans.x, min(spans.y, spans.z));
    var face = spans == vec3(span);
    if !orthographic {
        // A reversed-Z perspective projection stores the near distance here.
        let near = view.clip_from_view[3].z / max(dot(ray, -view.world_from_view[2].xyz), 1e-6);
        span = min(span, max(0.0, 1.0 - near));
    }
    let entry = exit_cell - dir * span;
    let step_cell = select(vec3(-1), vec3(1), positive);
    // Each component selects the low or high nibble of the empty box once.
    // Fold the ray origin into the intercept for every subsequent step.
    let shift = select(vec3(0u), vec3(4u), positive);
    let inverse = select(select(-stride, stride, positive), vec3(0.0), abs(dir) < vec3(1e-7));
    let bias = select(-entry * inverse, vec3(1e7), abs(dir) < vec3(1e-7));
    // Bias cell ownership at exact boundaries without biasing the hit depth.
    var cell = vec3<i32>(clamp(entry + sign(dir) * 0.0001, lo, hi - 0.0001));
    var walk = 0.0;
    var hit: PlantHit;
    for (var i = 0u; i < PLANT_STEPS; i++) {
        let column = i32(v.grid.z) + cell.x + i32(v.grid.x) * (cell.z + i32(v.grid.x) * cell.y);
        let voxel = textureLoad(plant_atlas, vec2(column, i32(v.data.x)), 0);
        if voxel.a > 0.0 {
            hit.position = end - ray * (span - walk);
            let clip = position_world_to_clip(hit.position);
            hit.inverse_w = 1.0 / clip.w;
            hit.depth = saturate(clip.z * hit.inverse_w);
            // Normals use the inverse transpose of the wind shear.
            let normal = vec3<f32>(select(vec3(0), -step_cell, face));
            let n = turn * normal.xz;
            hit.normal = normalize(vec3(n.x, normal.y - dot(n, v.axes.zw), n.y));
            // Linear RGB already includes local occlusion. Only the color
            // pass needs the pigment channel in alpha.
            hit.color = voxel;
            return hit;
        }
        // Transparent texels encode the lower and upper edges of an entire
        // empty box. Step to its first exit face, crossing ties together.
        let packed = vec3<u32>(voxel.rgb * 255.0 + 0.5);
        let edge = vec3<f32>((packed >> shift) & vec3(15u));
        let next = fma(edge, inverse, bias);
        walk = min(next.x, min(next.y, next.z));
        face = next == vec3(walk);
        let adjacent = vec3<i32>(edge) - vec3<i32>(!positive);
        cell = select(vec3<i32>(floor(entry + dir * walk)), adjacent, face);
        if walk >= span || any(vec3<u32>(cell) >= v.grid.xyx) {
            break;
        }
    }
    discard;
    return hit;
}
