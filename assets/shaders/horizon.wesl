// Approximate only geometry beyond the full voxel ring. Light, cloud cover,
// water haze and exposure still follow the near-field scene.
import bevy_pbr::render::{forward_io::{Vertex, decompress_vertex}, mesh_functions, mesh_view_bindings::{lights, view}, view_transformations::position_world_to_clip};
import voxel_render::water_optics::sky_light;
import voxel_render::weather_sky::cloud_shadow;
import voxel_render::cell_light::relative_exposure;
import super::voxel_fog::{apply_fog, fog};
import super::voxel_sun::daylight;
import super::landscape::{landscape_color, grain};
import super::water_reflection::sky_reflection;
import super::terrain_shadow::{terrain_visibility, relief};
import super::horizon_transition::distant_pixel;
import super::horizon_kind::{GROUND, CANOPY_START, WALL_START, WALL, LAMP_START, LAMP, TEXTURED_WALL};

// Carry the slot directly, avoiding a second mesh buffer read per terrain fragment.
struct HorizonVertex {
    @builtin(position) position: vec4<f32>,
    @location(0) world_position: vec4<f32>,
    @location(1) world_normal: vec3<f32>,
    @location(2) color: vec4<f32>,
    @location(3) @interpolate(flat) tag: u32,
}

struct HorizonSettings {
    // Inner and outer overlap, near radius in chunks and end of the detail fade.
    overlap: vec4<f32>,
    // Tile edge, coarse pitch, fine pitch and start of the detail fade, all in blocks.
    grid: vec4<f32>,
}

@group(constants::MATERIAL_BIND_GROUP) @binding(100)
var<uniform> horizon_settings: HorizonSettings;

// Bilinear filtering only over the pixel footprint at a material boundary
// keeps large texels sharp without a hard step as the camera moves.
@group(constants::MATERIAL_BIND_GROUP) @binding(126)
var coarse_paint: texture_2d_array<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(127)
var surface_sampler: sampler;
@group(constants::MATERIAL_BIND_GROUP) @binding(128)
var rock_bands: texture_2d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(129)
var landmark_blocks: texture_2d_array<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(131)
var fine_paint: texture_2d_array<f32>;

// Filter only over the pixel footprint at material boundaries. Return a
// continuous texel coordinate so both array sizes preserve identical edges.
fn pigment_grid(local: vec2<f32>, footprint: vec2<f32>, step: f32) -> vec2<f32> {
    let grid = clamp(local, vec2(0.0), vec2(horizon_settings.grid.x)) / step;
    let span = clamp(footprint * (0.55 / step), vec2(0.045), vec2(0.5));
    let weight = smoothstep(vec2(0.5) - span, vec2(0.5) + span, fract(grid));
    return floor(grid) + weight;
}

// A fine layer includes every parent texel at an even X/Z. Interpolate
// those four original samples in linear space without a duplicate coarse row.
fn parent_color(grid: vec2<f32>, layer: i32) -> vec4<f32> {
    let stride = i32(horizon_settings.grid.y / horizon_settings.grid.z);
    let lo = vec2<i32>(floor(grid)) * stride;
    let hi = min(lo + stride, vec2<i32>(textureDimensions(fine_paint)) - 1);
    let w = fract(grid);
    let top = mix(textureLoad(fine_paint, lo, layer, 0),
        textureLoad(fine_paint, vec2(hi.x, lo.y), layer, 0), w.x);
    let bottom = mix(textureLoad(fine_paint, vec2(lo.x, hi.y), layer, 0),
        textureLoad(fine_paint, hi, layer, 0), w.x);
    return mix(top, bottom, w.y);
}

// Cross-fade to the very same texels and triangles used outside the dense ring.
fn detail(distance_to_eye: f32) -> f32 {
    return 1.0 - smoothstep(horizon_settings.grid.w, horizon_settings.overlap.w, distance_to_eye);
}

// The pack's expanded band sequence repeats in signed world Y, even on slopes
// that cross several block layers in a single triangle.
fn cliff_color(height: f32, footprint: f32) -> vec3<f32> {
    let period = i32(textureDimensions(rock_bands).x);
    let y = height - 1.0;
    let row = (i32(floor(y)) % period + period) % period;
    let width = clamp(0.5 * footprint, 0.045, 0.5);
    let weight = smoothstep(0.5 - width, 0.5 + width, fract(y));
    return mix(textureLoad(rock_bands, vec2(row, 0), 0).rgb,
        textureLoad(rock_bands, vec2((row + 1) % period, 0), 0).rgb, weight);
}

// Keep the near overlap below the voxel surface. Outside it, the terrain
// moves continuously onto its parent triangles before a mesh can be retired.
@vertex
fn vertex(input: Vertex) -> HorizonVertex {
    let overlap = horizon_settings.overlap;
    let v = decompress_vertex(input, input.instance_index);
    let transform = mesh_functions::get_world_from_local(input.instance_index);
    var point = mesh_functions::mesh_position_local_to_world(transform, vec4(v.position, 1.0));
    let distance_to_eye = length(point.xz - view.world_position.xz);
    var out: HorizonVertex;
    out.tag = mesh_functions::get_tag(input.instance_index);
    out.color = v.color;
    out.world_normal = v.normal;
    if v.color.a < CANOPY_START {
        let fine = detail(distance_to_eye);
        // The worker stores a small signed displacement, never a half-precision world height.
        point.y += v.color.r * (1.0 - fine);
        out.color = vec4(v.position.xz, mix(v.color.g, v.color.b, fine), GROUND);
        // Normals on border vertices and the outer ring use centered differences
        // across both neighbors rather than the triangles of a single tile.
        let edge = min(v.position.xz, vec2(horizon_settings.grid.x) - v.position.xz);
        let weight = 1.0 - fine * smoothstep(0.0, 5.0, min(edge.x, edge.y));
        if weight > 0.0 {
            let dx = vec2(horizon_settings.grid.y, 0.0);
            let dz = vec2(0.0, horizon_settings.grid.y);
            let x = relief(point.xz - dx).x - relief(point.xz + dx).x;
            let z = relief(point.xz - dz).x - relief(point.xz + dz).x;
            out.world_normal = mix(v.normal, normalize(vec3(x, 2.0 * horizon_settings.grid.y, z)), weight);
        }
    }
    let natural_y = point.y;
    // Raise the terrain to meet the inner corner of the first transitioning column.
    // Very small negotiated radii can be narrower than the ordinary overlap.
    let lip = 1.0 - smoothstep(overlap.x, max(overlap.x + 1.0, overlap.y - 22.0), distance_to_eye);
    if v.color.a < WALL_START {
        // Tuck interpolated slopes below the nearest vertical risers, keeping
        // flat water at its original elevation and tree bases in the hillside.
        var under = 0.0;
        if v.color.a < CANOPY_START && distance_to_eye < overlap.y + 64.0 {
            let steepness = length(out.world_normal.xz) / max(out.world_normal.y, 0.2);
            under = min(3.0, 2.5 * steepness) * (1.0 - smoothstep(overlap.y + 4.0, overlap.y + 64.0, distance_to_eye));
        }
        point.y -= 0.68 + 17.0 * lip * lip + under;
    } else if v.color.a >= TEXTURED_WALL {
        // The coarsest mip supplies the real albedo for untinted and painted blocks.
        let layer = i32(v.color.a - TEXTURED_WALL);
        let level = i32(textureNumLevels(landmark_blocks)) - 1;
        let texel = textureLoad(landmark_blocks, vec2(0, 0), layer, level);
        out.color = vec4(v.color.rgb * texel.rgb, WALL);
    } else if v.color.a > LAMP_START {
        // Keep an exposed night window resolvable when the original block is
        // subpixel. Its center and depth remain anchored to the edited cell.
        let night = 1.0 - smoothstep(0.03, 0.46, sky_light.daylight);
        let gain = clamp(distance_to_eye * 0.0028 - 1.0, 0.0, 2.0);
        point = vec4(point.xyz + (fract(v.position) - 0.5) * gain * night, 1.0);
    }
    out.position = position_world_to_clip(point.xyz);
    out.world_position = vec4(point.xyz, natural_y);
    return out;
}

// Filter color transitions and voxel-size lighting details independently of geometry.
@fragment
fn fragment(in: HorizonVertex) -> @location(0) vec4<f32> {
    let overlap = horizon_settings.overlap;
    let point = in.world_position.xyz;
    let footprint = fwidth(in.world_position.w);
    let projected = fwidth(point);
    let pixels = fwidth(point.xz);
    // The lowered lip must not create a fake cliff or shadow itself. Evaluate
    // lighting at the sampled terrain surface while keeping depth continuous.
    let natural = vec3(point.x, in.world_position.w, point.z);
    let face_normal = normalize(cross(dpdy(natural), dpdx(natural)));
    let distance_to_eye = length(point.xz - view.world_position.xz);
    // A marker without a matching near mesh is the only representation.
    // Unloaded or still-meshing columns must not fade into a missing surface.
    let landmark = in.color.a > WALL_START;
    let tree = in.color.a > CANOPY_START && !landmark;
    if (distance_to_eye < overlap.x && !landmark) || distance_to_eye > fog.border_end + 1.0 {
        discard;
    }
    // Building tags carry the near overlap flag. Natural tags address the two arrays.
    var crossing = landmark && in.tag != 0u;
    if tree {
        let near = length(floor(point.xz / 32.0) - floor(view.world_position.xz / 32.0)) <= overlap.z;
        if near && (overlap.z < 4.0 || fog.border_end <= overlap.y) {
            discard;
        }
        crossing = near;
    }
    if crossing && !distant_pixel(in.position.xy, point.xz, overlap.z) {
        discard;
    }
    let scale = relative_exposure(view.exposure);
    let to_eye = normalize(view.world_position - point);
    // A partial face normal preserves lit facets on crowns and narrow ridge crests.
    var normal = normalize(mix(in.world_normal, face_normal, select(0.24, 0.65, tree)));
    // Anchor the voxel shading to integer addresses, including on steep cliffs.
    // Filter the axis that covers the most pixels instead of relying on range alone.
    let cell = floor(vec3(point.x, in.world_position.w, point.z));
    let resolution = 1.0 - smoothstep(0.72, 1.9, max(min(projected.x, projected.z), footprint));
    var occlusion = 0.0;
    var base = in.color.rgb;
    var water = 0.0;
    if !tree && !landmark {
        let first_fine = textureNumLayers(coarse_paint);
        let grid = horizon_settings.grid;
        var sample: vec4<f32>;
        if in.tag < first_fine {
            let uv = (pigment_grid(in.color.xy, pixels, grid.y) + 0.5) / vec2<f32>(textureDimensions(coarse_paint));
            sample = textureSampleLevel(coarse_paint, surface_sampler, uv, i32(in.tag), 0.0);
        } else {
            let layer = i32(in.tag - first_fine);
            let fine = detail(distance_to_eye);
            if fine < 1.0 {
                sample = parent_color(pigment_grid(in.color.xy, pixels, grid.y), layer);
            }
            if fine > 0.0 {
                let uv = (pigment_grid(in.color.xy, pixels, grid.z) + 0.5) / vec2<f32>(textureDimensions(fine_paint));
                sample = mix(sample, textureSampleLevel(fine_paint, surface_sampler, uv, layer, 0.0), fine);
            }
        }
        base = sample.rgb;
        water = sample.a;
        if in.color.z > 0.02 {
            let band = cliff_color(in.world_position.w, footprint);
            base = mix(base, band, smoothstep(0.25, 0.75, in.color.z) * (1.0 - smoothstep(1.0, 2.8, footprint)));
        }
    }
    if landmark {
        // Solid walls have exact face normals and no natural terrain overlap.
        normal = face_normal;
        occlusion = 0.21 * (1.0 - max(normal.y, 0.0));
    } else if tree {
        // Split the smooth macro crown into stable light and dark leaf clusters.
        let cluster = grain(vec3<i32>(cell));
        let whorl = grain(vec3<i32>(floor(cell * 0.5)));
        let shade = saturate(0.48 - 0.52 * normal.y - 0.73 * cluster - 0.32 * whorl);
        occlusion = 0.22 + 0.62 * mix(0.48, shade, resolution);
        base *= 1.0 + (cluster * 0.45 + whorl * 0.26) * resolution;
    } else if water < 0.25 {
        // Only shade individual risers when they cover enough pixels to resolve.
        let face = max(0.0, dot(to_eye.xz, normal.xz));
        let coverage = face / max(face + max(0.0, to_eye.y * normal.y), 0.001);
        let phase = abs(2.0 * fract(in.world_position.w - 0.5) - 1.0);
        let filter_width = max(0.04, footprint);
        let side = 1.0 - smoothstep(coverage - filter_width, coverage + filter_width, phase);
        let wall = normalize(vec3(normal.x, 0.001, normal.z));
        let step_normal = normalize(mix(vec3(0.0, 1.0, 0.0), wall, side));
        let strength = smoothstep(0.02, 0.21, length(normal.xz))
            * (1.0 - smoothstep(0.24, 0.83, footprint));
        normal = normalize(mix(normal, step_normal, 0.69 * strength));
        // Preserve the exposed earth on lit risers and the narrow occluded strip
        // where a tread meets the next uphill block, even on backlit mountains.
        let foot = 1.0 - smoothstep(0.04, 0.20 + footprint, abs(phase - coverage));
        let canopy = smoothstep(0.0, 11.0, relief(point.xz).y);
        occlusion = saturate(0.52 * canopy + 0.29 * (1.0 - normal.y)
            + strength * (0.27 * foot + 0.19 * side));
        let grass = smoothstep(0.015, 0.12, base.g - max(base.r, base.b));
        base *= mix(vec3(1.0), vec3(0.92, 0.65, 0.65), grass * side * strength);
    }
    var sun = vec3(0.0, 1.0, 0.0);
    if lights.n_directional_lights > 0u {
        sun = lights.directional_lights[0].direction_to_light;
    }
    let shade = terrain_visibility(natural, sun, 1.0);
    let beam = sky_light.beam.rgb * daylight(point) * cloud_shadow(point, sun) * shade;
    let diffuse = max(dot(sun, normal), 0.0);
    let ambient = 0.45 * lights.ambient_color.rgb * view.exposure;
    let bounce = sky_light.light * (0.14 + 0.24 * max(normal.y, 0.0));
    let direct = select(1.82, 1.52, tree) * diffuse * beam;
    // Reuse the natural block palette, attenuating subpixel grain at distance.
    let painted = landscape_color(cell, base, tree || base.g > base.r);
    let grain_weight = (1.0 - smoothstep(460.0, 1150.0, distance_to_eye))
        * mix(0.3, 1.22, resolution) * select(1.0, 0.1, water > 0.75);
    let pigment = mix(base, painted, grain_weight);
    var color = pigment * (ambient + (bounce + direct) * scale);
    color *= 1.0 - sky_light.air.w * (1.0 - sky_light.drift.w) * 0.18;
    color += base * sky_light.flash * scale;
    // Sheltered surfaces receive less diffuse light and scatter less sky into the eye.
    color *= 1.0 - 0.31 * occlusion;
    if landmark {
        // Approximate the indirect sky contribution on vertical walls beyond cascades.
        color = pigment * (ambient + (sky_light.light * 0.31 + 1.32 * diffuse * beam) * scale);
    }
    if in.color.a > LAMP_START {
        // Emission is local to these visible fragments. It never enters the
        // point-light list, shadow passes, or the terrain occluder texture.
        let night = 1.0 - smoothstep(0.03, 0.46, sky_light.daylight);
        let glow = pow(max(base, vec3(0.0)), vec3(2.5)) * (in.color.a - LAMP);
        color = 0.36 * color + glow * mix(0.65, 1.75, night);
    }
    // Ripples become subpixel out here. The same grazing reflection and
    // atmospheric sky as the water pass avoid a turquoise ring at the seam.
    if water > 0.75 {
        let ray = -to_eye;
        let reflected = vec3(ray.x, abs(ray.y), ray.z);
        let fresnel = 0.02 + 0.98 * pow(1.0 - saturate(abs(ray.y)), 5.0);
        // A steep cascade reflects broken water, unlike a level lake.
        let mirror = mix(0.14, 1.0, smoothstep(0.93, 0.999, normal.y));
        let surface = mix(color, sky_reflection(reflected, 1.0), fresnel * mirror);
        color = mix(color, surface, smoothstep(0.75, 1.0, water));
    }
    let skylight = 1.0 - 0.24 * occlusion * (1.0 - sky_light.air.w);
    return apply_fog(vec4(color, 1.0), point, skylight, 0.0, scale);
}
