// Approximate only geometry beyond the full voxel ring. Light, cloud cover,
// water haze and exposure still follow the near-field scene.
import bevy_pbr::render::{forward_io::{Vertex, decompress_vertex}, mesh_functions, mesh_view_bindings::{globals, lights, view}, view_transformations::position_world_to_clip};
import voxel_render::water_optics::sky_light;
import voxel_render::weather_sky::cloud_shadow;
import voxel_render::cell_light::relative_exposure;
import super::block_pages::{frame_layer, load_block};
import super::voxel_fog::{apply_fog, fog};
import super::voxel_sun::{daylight, sunlight};
import super::terrain_light::reflected_beam;
@if(ENVIRONMENT_MAP)
import bevy_pbr::render::mesh_view_bindings::{light_probes, environment_map_sampler};
@if(ENVIRONMENT_MAP && MULTIPLE_LIGHT_PROBES_IN_ARRAY)
import bevy_pbr::render::mesh_view_bindings::diffuse_environment_maps;
@if(ENVIRONMENT_MAP && !MULTIPLE_LIGHT_PROBES_IN_ARRAY)
import bevy_pbr::render::mesh_view_bindings::diffuse_environment_map;
@if(ENVIRONMENT_MAP)
import bevy_render::maths::quat_rotate;
import super::landscape::{landscape_color, grain};
import super::water_reflection::sky_reflection;
import super::terrain_shadow::{terrain_visibility, relief, relief_normal};
import super::horizon_transition::{EDGE_WIDTH, face_margin, voxel_margin};
import super::horizon_kind::{GROUND, CANOPY_START, WALL_START, WALL, LAMP_START, LAMP, TEXTURED_WALL};

// Carry the slot directly, avoiding a second mesh buffer read per terrain fragment.
struct HorizonVertex {
    @builtin(position) position: vec4<f32>,
    @location(0) world_position: vec4<f32>,
    @location(1) world_normal: vec3<f32>,
    @location(2) color: vec4<f32>,
    @location(3) @interpolate(flat) tag: u32,
    // Coverage-weighted cuts and the two grid weights. Rock identities never interpolate.
    @location(4) rock: vec4<f32>,
    // One signed axis offset for the whole wall, independent of its triangulation.
    @location(5) @interpolate(flat) plane: f32,
}

struct HorizonSettings {
    // Inner and outer overlap, near radius in chunks and end of the detail fade.
    overlap: vec4<f32>,
    // Tile edge, coarse pitch, fine pitch and start of the detail fade, all in blocks.
    grid: vec4<f32>,
    // Highest possible terrain or canopy sample in the current rolling map.
    shadow_peak: i32,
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
// Buildings share the near-field animation table even when its frames span several pages.
@group(constants::MATERIAL_BIND_GROUP) @binding(132)
var landmark_extra: texture_2d_array<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(135)
var<storage, read> landmark_animations: array<vec2<u32>>;
@group(constants::MATERIAL_BIND_GROUP) @binding(131)
var fine_paint: texture_2d_array<f32>;
// RGBA16Uint stores two biased heights, three packed indices and a bare-rock flag.
@group(constants::MATERIAL_BIND_GROUP) @binding(133)
var coarse_rocks: texture_2d_array<u32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(134)
var fine_rocks: texture_2d_array<u32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(136)
var<uniform> rock_colors: array<vec4<f32>, 9>;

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

// Morph cuts at the actual mesh vertices so rasterization follows the same triangles as height.
fn rock_planes(local: vec2<f32>, tag: u32, fine: f32) -> vec4<f32> {
    let grid = horizon_settings.grid;
    let first_fine = textureNumLayers(coarse_rocks);
    if tag < first_fine {
        let p = vec2<i32>(round(local / grid.y));
        return vec4(vec3<f32>(textureLoad(coarse_rocks, p, i32(tag), 0).xyw), 0.0);
    }
    let layer = i32(tag - first_fine);
    let p = vec2<i32>(round(local / grid.z));
    let current = vec3<f32>(textureLoad(fine_rocks, p, layer, 0).xyw);
    // Ground::append pins the perimeter to the coarse edge even during a teleport.
    let edge = any(local == vec2(0.0)) || any(local == vec2(grid.x));
    let weight = select(fine, 0.0, edge);
    var parent = current;
    var offset = p % 2;
    if weight < 1.0 && any(offset != vec2(0)) {
        // Ground::parents uses NE-SW on even coarse cells and NW-SE on odd ones.
        if all(offset == vec2(1)) && (p.x / 2 + p.y / 2) % 2 == 0 {
            offset.x = -1;
        }
        let a = textureLoad(fine_rocks, p - offset, layer, 0).xyw;
        let b = textureLoad(fine_rocks, p + offset, layer, 0).xyw;
        parent = vec3<f32>(a + b) * 0.5;
    }
    // Empty texels are all zero. Normalize after interpolation to exclude hidden columns.
    return vec4(mix(parent.xy, current.xy, weight), parent.z * (1.0 - weight), current.z * weight);
}

// Pick one complete sequence from the closest exposed corner. If the nearest is covered,
// crossing the closer bisector reaches the second closest corner, then the other axis.
fn rock_color(rocks: texture_2d_array<u32>, layer: i32, grid: vec2<f32>, stride: i32, shift: u32) -> vec3<f32> {
    let lo = vec2<i32>(floor(grid)) * stride;
    let hi = min(lo + stride, vec2<i32>(textureDimensions(rocks)) - 1);
    let f = fract(grid);
    let nearest = select(lo, hi, f >= vec2(0.5));
    var texel = textureLoad(rocks, nearest, layer, 0);
    if texel.w == 0u {
        let opposite = lo + hi - nearest;
        let delta = abs(f - 0.5);
        let second = select(vec2(nearest.x, opposite.y), vec2(opposite.x, nearest.y), delta.x <= delta.y);
        texel = textureLoad(rocks, second, layer, 0);
        if texel.w == 0u {
            texel = textureLoad(rocks, lo + hi - second, layer, 0);
        }
        if texel.w == 0u {
            texel = textureLoad(rocks, opposite, layer, 0);
        }
    }
    return rock_colors[(texel.z >> shift) & 15u].rgb;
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

// Keep the ground skirt under the voxel surface. Farther out, move the terrain
// onto its parent triangles before a mesh can be retired.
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
        out.rock = rock_planes(v.position.xz, out.tag, fine);
        out.color = vec4(v.position.xz, mix(v.color.g, v.color.b, fine), GROUND);
        // Normals on border vertices and the outer ring use centered differences
        // across both neighbors rather than the triangles of a single tile.
        let edge = min(v.position.xz, vec2(horizon_settings.grid.x) - v.position.xz);
        let weight = 1.0 - fine * smoothstep(0.0, 5.0, min(edge.x, edge.y));
        if weight > 0.0 {
            let slope = relief_normal(point.xz, horizon_settings.grid.y);
            out.world_normal = mix(v.normal, slope, weight);
        }
    }
    let natural_y = point.y;
    if v.color.a > WALL_START {
        // Pair inset lamps with their original voxel face before night expansion.
        // Only the cut uses this plane. Ordinary walls keep their exact sub-block depth.
        let lamp = v.color.a > LAMP_START && v.color.a < TEXTURED_WALL;
        let face = select(point.xyz, round(point.xyz), lamp);
        out.plane = dot(round(abs(v.normal)), face - view.world_position);
    }
    // Raise the terrain to meet the inner corner of the first transitioning column.
    // Very small negotiated radii can be narrower than the ordinary overlap.
    let lip = 1.0 - smoothstep(overlap.x, max(overlap.x + 1.0, overlap.y - 22.0), distance_to_eye);
    if v.color.a < CANOPY_START {
        // Let the lowered skirt meet the last voxel step by the cut. Leaving
        // it three blocks below the edge exposes a moving ledge at tree roots.
        var under = 0.0;
        if distance_to_eye < overlap.y {
            let steepness = length(out.world_normal.xz) / max(out.world_normal.y, 0.2);
            under = min(3.0, 2.5 * steepness) * (1.0 - smoothstep(overlap.y - EDGE_WIDTH, overlap.y, distance_to_eye));
            // The clearance under near risers must not pull a rock boundary down the wall.
            // Lift both coverage-weighted cuts in the natural height frame by the same amount.
            let lift = under * (out.rock.z + out.rock.w);
            out.rock = vec4(out.rock.xy + lift, out.rock.zw);
        }
        point.y -= 0.68 + 17.0 * lip * lip + under;
    } else if v.color.a < WALL_START {
        // Match CROWN_DROP in the mesh resolver. A moving terrain skirt would tear
        // the shared edge between a clipped crown and a stationary landmark.
        point.y -= 0.68;
    } else if v.color.a >= TEXTURED_WALL {
        // The coarsest mip supplies the real albedo for untinted and painted blocks.
        let base = min(u32(v.color.a - TEXTURED_WALL), arrayLength(&landmark_animations) - 1u);
        let layer = frame_layer(base, landmark_animations[base], globals.time);
        let level = i32(textureNumLevels(landmark_blocks)) - 1;
        let texel = load_block(landmark_blocks, landmark_extra, layer, vec2(0, 0), level);
        out.color = vec4(v.color.rgb * texel.rgb, WALL);
    } else if v.color.a > LAMP_START {
        // Keep an exposed night window resolvable when the original block is
        // subpixel. Its center and depth remain anchored to the edited cell.
        let night = 1.0 - smoothstep(0.03, 0.46, sky_light.daylight);
        let gain = clamp(distance_to_eye * 0.0028 - 1.0, 0.0, 2.0);
        point = vec4(point.xyz + (fract(v.position) - 0.5) * gain * night, 1.0);
    }
    out.position = position_world_to_clip(point.xyz);
    // Batch assembly removes coplanar overlaps. Preserve true depth even between close proxies.
    out.world_position = vec4(point.xyz, natural_y);
    return out;
}

// Use the rough voxel material's diffuse sky probe without evaluating local
// light clusters or sampling a glossy reflection for distant rock and soil.
fn sky_irradiance(normal: vec3<f32>) -> vec3<f32> {
    @if(ENVIRONMENT_MAP) {
        if light_probes.view_cubemap_index >= 0 {
            // Match Bevy's view rotation and left-handed cubemap coordinates.
            let axis = quat_rotate(light_probes.view_rotation, normal) * vec3(1.0, 1.0, -1.0);
            var sky: vec3<f32>;
            @if(MULTIPLE_LIGHT_PROBES_IN_ARRAY)
            sky = textureSampleLevel(diffuse_environment_maps[light_probes.view_cubemap_index],
                environment_map_sampler, axis, 0.0).rgb;
            @if(!MULTIPLE_LIGHT_PROBES_IN_ARRAY)
            sky = textureSampleLevel(diffuse_environment_map, environment_map_sampler, axis, 0.0).rgb;
            return sky * (light_probes.intensity_for_view * view.exposure);
        }
    }
    return vec3(0.0);
}

// The horizon is ordinary opaque geometry. Only the visible representation writes depth.
@fragment
fn fragment(in: HorizonVertex) -> @location(0) vec4<f32> {
    let overlap = horizon_settings.overlap;
    let point = in.world_position.xyz;
    let footprint = fwidth(in.world_position.w);
    let projected = fwidth(point);
    let pixels = fwidth(point.xz);
    // The lowered lip must not create a fake cliff or shadow itself. Evaluate
    // lighting at the sampled surface, retaining the actual mesh depth.
    let natural = vec3(point.x, in.world_position.w, point.z);
    let face_normal = normalize(cross(dpdy(natural), dpdx(natural)));
    let distance_to_eye = length(point.xz - view.world_position.xz);
    let landmark = in.color.a > WALL_START;
    let tree = in.color.a > CANOPY_START && !landmark;
    // Keep the opaque ground behind steps and leaf holes. A missing near
    // landmark has no partner, so it always retains its full silhouette.
    if (distance_to_eye < overlap.x && !landmark) || distance_to_eye > fog.border_end + 1.0 {
        discard;
    }
    if tree && (overlap.z < 4.0 || fog.border_end <= overlap.y) {
        // Tiny views and a loading horizon have no tagged near geometry yet.
        if length(floor(point.xz / 32.0) - floor(view.world_position.xz / 32.0)) <= overlap.z {
            discard;
        }
    } else if tree {
        // Crown meshes can miss the real branches by a few blocks. Keep one
        // coarse grid step of overlap for depth testing.
        if voxel_margin(point, overlap.z, horizon_settings.grid.y) > 0.0 {
            discard;
        }
    } else if landmark && in.tag != 0u {
        // The complementary comparison gives an exact tie to the landmark.
        if face_margin(in.position, point, in.world_normal, in.plane, overlap.z) > 0.0 {
            discard;
        }
    }
    let scale = relative_exposure(view.exposure);
    let to_eye = normalize(view.world_position - point);
    // A partial face normal preserves lit facets on crowns and narrow ridge crests.
    var normal = normalize(mix(in.world_normal, face_normal, select(0.24, 0.65, tree)));
    // Anchor the voxel shading to integer addresses, including on steep cliffs.
    // Filter the axis that covers the most pixels instead of relying on range alone.
    let cell = floor(vec3(point.x, in.world_position.w, point.z));
    let resolution = 1.0 - smoothstep(0.72, 1.9, max(min(projected.x, projected.z), footprint));
    // The mean of several visible face normals is shorter than a unit
    // vector. Keep that length for the beam after normalizing the direction.
    var projected_area = 1.0;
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
        let coverage = in.rock.z + in.rock.w;
        if coverage > 0.0 && water < 1.0 {
            // Undo Ground::rock_data's bias of -(ChunkPos::MIN_Y * 32 - 1) = 1. At a cut
            // the lower layer already owns the cell.
            let cuts = in.rock.xy / coverage - 1.0;
            let y = natural.y - 1.0;
            let shift = select(0u, 4u, y <= cuts.x) + select(0u, 4u, y <= cuts.y);
            let local = clamp(in.color.xy, vec2(0.0), vec2(grid.x));
            var color = vec3(0.0);
            if in.tag < first_fine {
                color = rock_color(coarse_rocks, i32(in.tag), local / grid.y, 1, shift);
            } else {
                // The coarse grid occupies the even texels. Blend resolved linear colors only.
                let layer = i32(in.tag - first_fine);
                if in.rock.z > 0.0 {
                    let stride = i32(grid.y / grid.z);
                    color += rock_color(fine_rocks, layer, local / grid.y, stride, shift) * in.rock.z;
                }
                if in.rock.w > 0.0 {
                    color += rock_color(fine_rocks, layer, local / grid.z, 1, shift) * in.rock.w;
                }
                color /= coverage;
            }
            base = mix(base, color, min(coverage, 1.0 - water));
        }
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
        // Project the two axis-aligned voxel walls separately. A back-facing
        // wall cannot cancel the visible wall or tilt its light away from the sun.
        let visible = max(to_eye.xz * normal.xz, vec2(0.0));
        let face = visible.x + visible.y;
        let coverage = face / max(face + max(0.0, to_eye.y * normal.y), 0.001);
        let phase = abs(2.0 * fract(in.world_position.w - 0.5) - 1.0);
        let filter_width = max(0.04, footprint);
        let side = 1.0 - smoothstep(coverage - filter_width, coverage + filter_width, phase);
        let wall = vec3(sign(normal.x) * visible.x, 0.0, sign(normal.z) * visible.y) / max(face, 0.001);
        let step_normal = mix(vec3(0.0, 1.0, 0.0), wall, side);
        let strength = smoothstep(0.02, 0.21, length(normal.xz))
            * (1.0 - smoothstep(0.24, 0.83, footprint));
        // Blend toward the projected mean only while a step is resolvable.
        let aggregate = mix(normal, step_normal, 0.84 * strength);
        projected_area = max(length(aggregate), 0.001);
        normal = aggregate / projected_area;
        // Preserve the exposed earth on lit risers and the narrow occluded strip
        // where a tread meets the next uphill block, even on backlit mountains.
        let foot = 1.0 - smoothstep(0.04, 0.20 + footprint, abs(phase - coverage));
        let canopy = smoothstep(0.0, 11.0, relief(point.xz).y);
        // Open vertical faces have full corner light. Concentrate the
        // occlusion where a step meets its neighbor and below crowns.
        occlusion = saturate(0.52 * canopy + strength * (0.64 * foot + 0.20 * side));
        let grass = smoothstep(0.015, 0.12, base.g - max(base.r, base.b));
        base *= mix(vec3(1.0), vec3(0.92, 0.65, 0.65), grass * side * strength);
    }
    var sun = vec3(0.0, 1.0, 0.0);
    if lights.n_directional_lights > 0u {
        sun = lights.directional_lights[0].direction_to_light;
    }
    // Neither the voxel BRDF nor the proxy surfaces receive direct light
    // on a back face. Skip the terrain and cloud marches there.
    let diffuse = max(dot(sun, normal), 0.0);
    var visibility = 0.0;
    if diffuse > 0.0 {
        // Stop the march once even the broadest penumbra clears the highest loaded tree.
        visibility = terrain_visibility(natural, sun, 1.0, f32(horizon_settings.shadow_peak))
            * cloud_shadow(point, sun);
    }
    let ambient = 0.45 * lights.ambient_color.rgb * view.exposure;
    // Textured walls already carry the near block's average albedo. Give them
    // the same light response too, leaving luminous windows on their own path.
    let dry_solid = !tree && in.color.a <= LAMP_START && water < 0.25;
    // Dark hosts can look flat even in full sunlight. Bring the same
    // world-locked patches onto dark or shaded risers while the eye can
    // resolve a block. Pale sunlit rock retains the near texture mean.
    var pigment = base;
    if distance_to_eye < 1150.0 {
        let rock = saturate(in.rock.z + in.rock.w) * (1.0 - smoothstep(0.45, 0.95, normal.y));
        let dark = 1.0 - smoothstep(0.08, 0.32, base.g);
        let shadow = 1.0 - smoothstep(0.02, 0.24, diffuse * visibility);
        let pattern = max(smoothstep(overlap.y + 48.0, overlap.y + 160.0, distance_to_eye),
            rock * max(dark, 0.75 * shadow) * resolution);
        let grain_weight = (1.0 - smoothstep(460.0, 1150.0, distance_to_eye))
            * mix(0.3, 1.22, resolution) * select(1.0, 0.1, water > 0.75)
            * select(1.0, pattern, dry_solid);
        // Broad sunlit surfaces need no procedural pigment near the voxel boundary.
        if grain_weight > 0.0 {
            let painted = landscape_color(cell, base, tree || base.g > base.r);
            pigment = mix(base, painted, grain_weight);
        }
    }
    let rain = sky_light.air.w * (1.0 - sky_light.drift.w);
    var color: vec3<f32>;
    if dry_solid && lights.n_directional_lights > 0u {
        // The near shader applies AO to albedo and lights it in exposed
        // radiometric units. A fixed daylight gain loses both sun and sky energy.
        let albedo = pigment * (1.0 - 0.31 * occlusion);
        let wet = rain * max(normal.y, 0.0);
        color = albedo * (ambient + sky_irradiance(normal));
        if visibility > 0.0 {
            let response = reflected_beam(albedo, normal, to_eye, sun, wet);
            color += response * sunlight(natural) * (view.exposure * visibility * projected_area);
        }
        color *= 1.0 - 0.22 * wet;
    } else {
        // Keep the stylized crown, water and lamp responses and the
        // standalone material preview without a directional light.
        let beam = sky_light.beam.rgb * daylight(point) * visibility;
        let bounce = sky_light.light * (0.14 + 0.24 * max(normal.y, 0.0));
        let direct = select(1.82, 1.52, tree) * diffuse * beam;
        color = pigment * (ambient + (bounce + direct) * scale);
        color *= 1.0 - rain * 0.18;
        color += base * sky_light.flash * scale;
        color *= 1.0 - 0.31 * occlusion;
        if landmark {
            color = pigment * (ambient + (sky_light.light * 0.31 + 1.32 * diffuse * beam) * scale);
        }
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
