// Voxel forward fragment shader: samples the block texture array (with
// per-layer frame animation), lights terrain and transparent surfaces, then applies fog.

@if(VOXEL_BLEND)
import voxel_render::water_surface::surface_color;
@if(VOXEL_BLEND)
import super::water_above::{current_normal, stream_color, water_above};
@if(VOXEL_BLEND)
import super::water_foam::{FOAM, foam_cover, impact_foam};
@if(VOXEL_BLEND)
import voxel_render::water_normals::stream_ripples;
@if(VOXEL_BLEND)
import voxel_render::water_optics::{water_normal, water_normal_sampler};
@if(VOXEL_BLEND)
import super::water_refraction::{WaterBed, bed_behind};
import voxel_render::water_optics::{sky_light, water_light};
import super::block_pages::{MILLIS_PER_SECOND, frame_layer, sample_block};
import super::voxel_fog::apply_fog;
import super::terrain_shadow::terrain_visibility;
@if(!VOXEL_BLEND && !VOXEL_CLASSIC)
import super::terrain_light::terrain_lighting;
import voxel_render::weather_sky::cloud_shadow;
@if(VOXEL_CLASSIC)
import super::voxel_fog::fog;
@if(VOXEL_CLASSIC)
import voxel_render::classic::{classic_fog, classic_light, face_shade};
@if(VOXEL_FOLIAGE)
import super::voxel_foliage::foliage_backlight;
import super::voxel_io::{VoxelOutput, block_base};
@if(MAY_DISCARD && !VOXEL_PLANT && !VOXEL_CLASSIC)
import super::horizon_transition::{EDGE_WIDTH, face_margin};
@if(MAY_DISCARD && !VOXEL_PLANT && !VOXEL_CLASSIC)
import super::terrain_shadow::{relief, relief_normal};
@if(VOXEL_PLANT)
import super::plant::{PlantVertex, trace_plant};
@if(VOXEL_PLANT_DEPTH && DEPTH_PREPASS)
import bevy_pbr::prepass::utils::prepass_depth;
import voxel_render::voxel_biome::{biome_color, item_color, seam_color};
import super::voxel_normal::surface_normal;
@if(VOXEL_BLEND)
import super::voxel_packed::{AO_MIN, AO_MAX};
import super::voxel_sun::{beyond_shadows, daylight, sun_visible};
import voxel_render::cell_light::{LAMP_COLOR, LightShares, illuminate_cell, lamp_dim, light_shares, relative_exposure};
@if(VOXEL_HELD_LIGHT)
import super::voxel_lamp::held_lamp;
@if(VOXEL_HELD_LIGHT || VOXEL_COLORED_LIGHT)
import super::voxel_lamp::local_visibility;
@if(VOXEL_COLORED_LIGHT)
import super::voxel_lamp::block_light_color;
import bevy_pbr::render::mesh_view_bindings::{lights, view};
import bevy_pbr::render::{
    forward_io::{FragmentOutput, VertexOutput},
    mesh_view_bindings::globals,
    mesh_functions::get_tag,
    pbr_fragment::pbr_input_from_standard_material,
    pbr_functions::{alpha_discard, apply_pbr_lighting, main_pass_post_lighting_processing}
};

@group(constants::MATERIAL_BIND_GROUP) @binding(100)
var block_array: texture_2d_array<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(101)
var block_sampler: sampler;
// Physical paging is independent of the logical animation and emission tables.
@group(constants::MATERIAL_BIND_GROUP) @binding(132)
var extra_array: texture_2d_array<f32>;
// [frames, frame_ms] per logical layer.
@group(constants::MATERIAL_BIND_GROUP) @binding(102)
var<storage, read> animations: array<vec2<u32>>;
// Flowing water's own array of larger frames, like vanilla 32-pixel `water_flow`, and its
// [frames, frame_ms] per layer. Only blended surfaces sample it.
@if(VOXEL_BLEND)
@group(constants::MATERIAL_BIND_GROUP) @binding(108)
var fluid_array: texture_2d_array<f32>;
@if(VOXEL_BLEND)
@group(constants::MATERIAL_BIND_GROUP) @binding(109)
var<storage, read> fluid_animations: array<vec2<u32>>;

// Opacity of water in classic rendering, as the classic game's water texture has.
const CLASSIC_WATER_ALPHA: f32 = 0.7;

// Brightest-channel range over which emissive texels fade in above their layer's threshold;
// `EmissionMeta::threshold` documents it for texture authors.
const EMISSION_FADE: f32 = 0.15;

// Terrain, held items and the still side of flowing water all resolve the final frame first.
fn sample_frame(base: u32, uv: vec2<f32>, dx: vec2<f32>, dy: vec2<f32>) -> vec4<f32> {
    let layer = frame_layer(base, animations[base], globals.time);
    return sample_block(block_array, extra_array, block_sampler, layer, uv, dx, dy);
}

// A face's `color` in classic rendering: lit by its cell's `sky` and `block` light levels
// (0..1) and, when `shaded`, the classic shade of `normal`, then fogged at `position`.
// `water` faces take the classic game's water opacity.
@if(VOXEL_CLASSIC)
fn classic_surface(color: vec4<f32>, position: vec3<f32>, normal: vec3<f32>, sky: f32, block: f32, shaded: bool, water: bool) -> vec4<f32> {
    var to_sun = vec3(0.0, 1.0, 0.0);
    if lights.n_directional_lights > 0u {
        to_sun = lights.directional_lights[0].direction_to_light;
    }
    var shade = 1.0;
    if shaded {
        shade = face_shade(normal);
    }
    let lit = color.rgb * classic_light(sky, block, sky_light.sky_factor, shade);
    let alpha = select(color.a, CLASSIC_WATER_ALPHA, water);
    let fogged = classic_fog(lit, position - view.world_position, to_sun, fog);
    return vec4(fogged, alpha);
}

@if(VOXEL_PLANT)
struct PlantColorDepth {
    @location(0) color: vec4<f32>,
    @builtin(frag_depth) depth: f32,
}

// Shade the first occupied voxel just like any other lit terrain surface.
@if(VOXEL_PLANT)
@fragment
fn fragment(v: PlantVertex) -> PlantColorDepth {
    let hit = trace_plant(v);
    // A custom fragment depth defers hardware rejection until after lighting.
    // With a depth prepass, omit shading only if all samples are closer.
    @if(VOXEL_PLANT_DEPTH && DEPTH_PREPASS) {
        var depth = prepass_depth(v.position, 0u);
        @if(MULTISAMPLED) {
            let depths = vec4(depth, prepass_depth(v.position, 1u),
                prepass_depth(v.position, 2u), prepass_depth(v.position, 3u));
            depth = min(min(depths.x, depths.y), min(depths.z, depths.w));
        }
        if hit.depth < depth {
            discard;
        }
    }
    var surface: VoxelOutput;
    surface.position = vec4(v.position.xy, hit.depth, hit.inverse_w);
    surface.world_position = vec4(hit.position, 1.0);
    surface.world_normal = hit.normal;
    surface.uv_b = vec2(0.0, 2.0 * f32(v.data.y) + 1.0);
    surface.color = vec4(1.0);
    surface.instance_index = v.instance_index;
    // Alpha 255 keeps petals, berries and frost in their original colors.
    // A transparent swatch leaves the source pigment unchanged.
    let tint = select(v.swatch.a, 0.0, hit.color.a == 1.0);
    let pigment = mix(hit.color.rgb, hit.color.aaa * v.swatch.rgb, tint);
    let lit = shade_surface(surface, true, vec4(pigment, 1.0));
    return PlantColorDepth(lit.color, hit.depth);
}
@else
@fragment
fn fragment(in: VoxelOutput, @builtin(front_facing) is_front: bool) -> FragmentOutput {
    return shade_surface(in, is_front, vec4(1.0));
}

// Adapt the centroid-interpolated inputs to Bevy's standard PBR interface locally.
fn shade_surface(in: VoxelOutput, is_front: bool, plant_color: vec4<f32>) -> FragmentOutput {
    var vertex: VertexOutput;
    vertex.position = in.position;
    vertex.world_position = in.world_position;
    // Share gradients between tilted normals and water tangents before divergent discard.
    @if(!VOXEL_PLANT)
    let dx = dpdx(in.world_position.xyz);
    @if(!VOXEL_PLANT)
    let dy = dpdy(in.world_position.xyz);
    // Keep gradients valid across a retiring triangle but reject fully
    // distant pixels before looking up the block, biome, or material.
    @if(!VOXEL_PLANT)
    let ddx = dpdx(in.uv);
    @if(!VOXEL_PLANT)
    let ddy = dpdy(in.uv);
    @if(MAY_DISCARD && !VOXEL_PLANT && !VOXEL_CLASSIC)
    // Match the paired wall's pixel-center intersection, even on a merged quad.
    let margin = face_margin(in.position, in.world_position.xyz, in.world_normal, in.horizon.z, in.horizon.x);
    @if(MAY_DISCARD && !VOXEL_PLANT && !VOXEL_CLASSIC)
    if margin <= 0.0 {
        discard;
    }
    @if(VOXEL_PLANT)
    vertex.world_normal = in.world_normal;
    @else
    vertex.world_normal = surface_normal(in.world_normal, dx, dy, is_front);
    vertex.uv = in.uv;
    vertex.uv_b = in.uv_b;
    vertex.instance_index = in.instance_index;
    @if(VERTEX_COLORS)
    vertex.color = in.color;
    // The sign of AO marks water without another vertex attribute or translucent draw.
    let water = in.uv_b.y < 0.0;
    // Only blended pipelines see back faces; keeping `discard` out of opaque pipelines
    // preserves early depth rejection.
    @if(VOXEL_BLEND) {
        if !is_front && !water {
            discard;
        }
        // Lighting, glints and refraction must all see the same interpolated
        // slope instead of switching back to a triangle normal for the PBR pass.
        if in.still_layer != 0 && dot(in.world_normal, in.world_normal) > 1e-6 {
            vertex.world_normal = normalize(in.world_normal);
        }
    }
    var pbr_input = pbr_input_from_standard_material(vertex, is_front);
    @if(VOXEL_BLEND) {
        // Water faces take only the night ambient share that keeps their texture dimming
        // with the light the water scatters; daylight still lights them in full.
        if water {
            pbr_input.diffuse_occlusion *= sky_light.water_ambient;
        }
    }

    // Only negative layers use the separate fluid table. Other passes share block_base.
    var texel: vec4<f32>;
    // Zero leaves the wave model to still water. A moving surface carries its own
    // rippled normal so reflection and refraction follow the same path as the sprite.
    @if(VOXEL_BLEND)
    var current = vec4(0.0);
    // Both the moving strip and its impact use the same chunk-continuous phase.
    @if(VOXEL_BLEND)
    let stream_position = vec3(in.uv.x, in.world_position.y, in.uv.y);
    @if(VOXEL_BLEND) {
        // Flowing water encodes its fluid array layer as -(layer + 1). Explicit gradients
        // keep both lookups valid inside a branch that varies per fragment.
        if in.uv_b.x < 0.0 {
            let base = min(u32(-in.uv_b.x - 0.5), arrayLength(&fluid_animations) - 1u);
            let animation = fluid_animations[base];
            let layer = i32(frame_layer(base, animation, globals.time));
            let period = max(1.0, f32(animation.x) * f32(animation.y));
            let cycles = select(0.0, globals.time * MILLIS_PER_SECOND / period, animation.x > 1u);
            if in.still_layer != 0 {
                texel = stream_color(fluid_array, block_sampler, layer, stream_position, in.current.xz, dx, dy);
                @if(!VOXEL_CLASSIC) {
                    if is_front {
                        current = vec4(stream_ripples(water_normal, water_normal_sampler, stream_position, vertex.world_normal,
                            in.current.xyz, max(length(dx), length(dy)), cycles), 1.0);
                    }
                }
            } else {
                // Explicitly authored or editable faces still use their own UV basis.
                texel = textureSampleGrad(fluid_array, block_sampler, in.uv, layer, ddx, ddy);
                @if(!VOXEL_CLASSIC) {
                    if is_front {
                        let tangent = dy * ddx.x - dx * ddy.x;
                        let sign_v = sign(ddx.x * ddy.y - ddx.y * ddy.x);
                        let downstream = tangent * (sign_v * inverseSqrt(max(dot(tangent, tangent), 1e-20)));
                        current = vec4(current_normal(in.uv - vec2(0.0, fract(cycles)), vertex.world_normal,
                            downstream, max(length(ddx), length(ddy))), 1.0);
                    }
                }
            }
        } else {
            let base = block_base(in, arrayLength(&animations) - 1u);
            texel = sample_frame(base, in.uv, ddx, ddy);
        }
    } @else {
        @if(VOXEL_PLANT) {
            texel = plant_color;
        } @else {
            var solid_voxel = false;
            @if(VERTEX_COLORS)
            solid_voxel = (in.biome & 0x10000u) != 0u;
            texel = vec4(1.0);
            if !solid_voxel {
                // The selected world variant owns its animation entry, which can cross pages.
                let base = block_base(in, arrayLength(&animations) - 1u);
                texel = sample_frame(base, in.uv, ddx, ddy);
            }
        }
    }

    // Both light channels are constant on a quad. Only corner AO interpolates within a packed level.
    var packed_light = abs(in.uv_b.y);
    if packed_light == 0.0 {
        // Shared item geometry receives its cell light from Bevy's per-instance mesh tag.
        // The next byte is the biome row. Keep the light nibble pair independent.
        packed_light = 2.0 * f32(get_tag(in.instance_index) & 255u) + 1.0;
    }
    let levels = floor(packed_light * 0.5);
    let sky_deficit = floor(levels / 16.0);
    let sky = 1.0 - sky_deficit / 15.0;
    let level = levels - 16.0 * sky_deficit;
    var modulation = vec3<f32>(packed_light - 2.0 * levels);
    @if(VOXEL_BLEND) {
        if in.uv_b.x < 0.0 {
            // Decode the optical weight using the same endpoints as the vertex unpacker.
            current.w = smoothstep(AO_MIN, AO_MAX, modulation.x);
            if in.still_layer != 0 {
                // A shared corner can cancel opposing currents. Carry the quiet
                // layer across this transition as well as its wind-driven normal.
                current.w *= smoothstep(0.0, 0.45, length(in.current.xyz));
                if current.w < 1.0 {
                    let still = min(u32(abs(in.still_layer)) - 1u, arrayLength(&animations) - 1u);
                    let calm = sample_frame(still, in.uv, dx.xz, dy.xz);
                    texel = mix(calm, texel, current.w);
                }
            }
            modulation = vec3(1.0);
            @if(!VOXEL_CLASSIC) {
                if is_front {
                    // The strip and its pack opacity multiply to 17%. Keep rock visible
                    // through a moving sheet without washing out the animated pigment.
                    let coverage = max(texel.a, min(CLASSIC_WATER_ALPHA, 4.0 * texel.a));
                    texel.a = mix(texel.a, coverage, current.w);
                }
            }
        }
    }
    @if(MAY_DISCARD && !VOXEL_PLANT && !VOXEL_CLASSIC) {
        // Soften step lighting on natural ground only. Keep the geometric
        // normal for shadow bias, the original texture alpha and the real depth.
        if in.horizon.y > 0.0 && margin < EDGE_WIDTH {
            let point = in.world_position.xyz;
            let gap = abs(relief(point.xz).x - point.y);
            let weight = (1.0 - smoothstep(0.0, EDGE_WIDTH, margin)) * (1.0 - smoothstep(2.0, 6.0, gap));
            let slope = relief_normal(point.xz, 4.0);
            pbr_input.N = normalize(mix(pbr_input.N, slope, weight * 0.82));
            modulation = mix(modulation, vec3(0.9), weight * 0.72);
        }
    }
    var shaded = true;
    @if(VERTEX_COLORS && !VOXEL_PLANT) {
        // RGB carries paint, linearized per vertex; the fourth channel controls lighting independently of opacity.
        var pigment = in.color.rgb;
        // Recover the owning voxel before any shading. Normal-axis boundaries
        // stay exact even on steep slopes across independently meshed chunks.
        var normal = in.world_normal;
        @if(VOXEL_BLEND) {
            // The lighting normal can lean across a diagonal waterfall.
            // Keep biome ownership on the geometric side of the boundary.
            if in.still_layer < 0 {
                normal = surface_normal(vec3(0.0), dx, dy, is_front);
            }
        }
        let walls = round(in.world_position.xyz) - step(vec3(0.5), normal);
        let owner = select(floor(in.world_position.xyz), walls, abs(normal) > vec3(0.999));
        let role = in.biome & 3u;
        @if(!VOXEL_CLASSIC) {
            if role != 0u {
                var swatch: vec4<f32>;
                if in.uv_b.y == 0.0 {
                    let row = (get_tag(in.instance_index) >> 8u) & 255u;
                    swatch = item_color(row, role);
                } else if in.biome >= 256u {
                    swatch = seam_color(owner.xz, in.world_position.xz, role, (in.biome >> 8u) & 255u);
                } else {
                    swatch = biome_color(owner.xz, role);
                }
                if (in.biome & 0x10000u) != 0u {
                    // The volume mask is linear intensity, not coverage. Fixed
                    // petals and snow have role zero and bypass this branch.
                    let mask = f32((in.biome >> 8u) & 255u) / 255.0;
                    pigment = mix(pigment, swatch.rgb * mask, swatch.a);
                } else {
                    // Linear-space species mix is identical to the inventory rasterizer.
                    pigment = mix(pigment, swatch.rgb, swatch.a * select(1.0, 0.11, role == 2u));
                }
            }
        }
        // Surface texture, biome and lighting supply the variation. A separate
        // per-cell colour offset would make identical carried materials disagree.
        if in.color.a > 1.5 {
            let soil = vec3(0.115, 0.069, 0.044) * (0.65 + 1.7 * pigment.g);
            // The original model normal selects the same sides and underside
            // even after rotating a held or dropped stack.
            if in.color.a > 2.5 {
                pigment = soil;
            } else {
                pigment *= vec3(0.93, 0.97, 1.03);
            }
        }
        @if(VOXEL_BLEND) {
            // A water-source preview has no scene bed or wave pass. Give
            // its still waterline enough contrast to read against the hand.
            if in.uv_b.y == 0.0 && role == 3u {
                let rim = min(fract(in.uv), 1.0 - fract(in.uv));
                texel.a = select(0.42, 0.78, min(rim.x, rim.y) < 0.035);
            }
        }
        modulation *= pigment;
        shaded = in.color.a > 0.5;
    }

    var surface = texel * vec4(modulation, 1.0);
    // The air side of water reads the bed behind it once, for its foam and its optics.
    // Shore foam is mixed in after the biome tint so it stays white, and lit with the texture.
    // Impact foam also works in views without a scene copy, including classic.
    var foam = 0.0;
    @if(VOXEL_BLEND)
    var churn = 0.0;
    @if(VOXEL_BLEND)
    var below: WaterBed;
    @if(VOXEL_BLEND) {
        if is_front && water {
            // Reuse the same phase origin as the current across chunk seams.
            if in.current.w > 0.0 {
                churn = impact_foam(stream_position, in.current, globals.time);
            }
            @if(!VOXEL_CLASSIC) {
                below = bed_behind(in.position, length(view.world_position - in.world_position.xyz));
                // A shallow stream lies close to its entire bed. Only calm
                // upper surfaces should take the ordinary shore-depth foam.
                if current.w < 1.0 && in.still_layer >= 0 {
                    foam = (1.0 - current.w) * foam_cover(in.world_position.xyz, vertex.world_normal, below, sky);
                }
                surface = vec4(mix(surface.rgb, FOAM, foam), mix(surface.a, 1.0, foam));
            } @else {
                surface = vec4(mix(surface.rgb, FOAM, churn), surface.a);
            }
        }
    }
    pbr_input.material.base_color = alpha_discard(
            pbr_input.material.flags,
            pbr_input.material.alpha_cutoff,
            surface,
        );

    var out: FragmentOutput;
    out.color = pbr_input.material.base_color;
    // Classic rendering, while shaders are off, lights and fogs the texture its own way;
    // nothing below runs.
    @if(VOXEL_CLASSIC) {
        out.color = classic_surface(out.color, in.world_position.xyz, vertex.world_normal, sky, level / 15.0, shaded, water);
        return out;
    }
    // Exactly 1 at EV 13, where the options keep exposure unless eye adaptation or
    // compensation can move it; without VOXEL_EXPOSURE the constant folds away.
    var exposure_scale = 1.0;
    @if(VOXEL_EXPOSURE) {
        exposure_scale = relative_exposure(view.exposure);
    }
    let block_light = level / 15.0;
    // Whether this face takes the detailed ambient light. Water keeps the model it was tuned
    // under, and without VOXEL_AMBIENT, as on integrated GPUs, every face takes the cheaper
    // old model, which dims all of a face's sky and sun light by the squared sky light.
    var detailed = false;
    @if(VOXEL_AMBIENT) {
        detailed = !water;
    }
    // How the cell's sky light shares out ambient light, sunlight and cave light.
    var shares: LightShares;
    if detailed {
        let view_z = (view.view_from_world * vec4(in.world_position.xyz, 1.0)).z;
        shares = light_shares(sky, beyond_shadows(view_z), sky_light.cave_brightness);
        // Bevy's PBR light comes back as sunlight plus ambient light, and only the sum can be
        // scaled by the sun's share below; the ambient light is divided by it beforehand, so
        // it ends up with its own share. Sky light dims only the ambient light; the sun
        // follows the shadow map instead.
        let ambient = shares.ambient / max(shares.direct, 1e-4);
        pbr_input.diffuse_occlusion *= ambient;
        pbr_input.specular_occlusion *= ambient;
    }
    // Snow does not create a specular film of water.
    let wet = sky_light.air.w * (1.0 - sky_light.drift.w) * sky * sky * max(0.0, vertex.world_normal.y);
    var lit: vec3<f32>;
    if shaded {
        @if(!VOXEL_BLEND && !VOXEL_CLASSIC) {
            out.color = terrain_lighting(pbr_input, wet);
        }
        @else {
            out.color = apply_pbr_lighting(pbr_input);
        }
        lit = out.color.rgb;
        @if(VOXEL_FOLIAGE) {
            // The outer ring uses the cutout pipeline for clipping, even on opaque stone.
            var backlight = 1.0;
            @if(MAY_DISCARD && !VOXEL_PLANT) {
                backlight -= in.horizon.y;
            }
            // A solid face never transmits light, even on the cutout pipeline.
            if backlight > 0.0 {
                lit += foliage_backlight(pbr_input.material.base_color.rgb, in.world_position.xyz, pbr_input.N);
            }
        }
        if detailed {
            lit *= shares.direct;
        }
    } else {
        // Faces without directional shading, like vanilla unshaded plants, take the daylight
        // that reaches them and the night's ambient light, at the 0.45 share Bevy's ambient
        // term gives the rough faces around them. The daylight share is relative to EV 13;
        // the ambient term is already exposed.
        let night = 0.45 * lights.ambient_color.rgb * view.exposure;
        let day = daylight(in.world_position.xyz) * exposure_scale * sky_light.beam.rgb;
        if !detailed {
            lit = out.color.rgb * (day + night);
        } else {
            // The rest of the daylight is the sun's, which the shadow map lets through; the
            // sky's share stays, as it does for PBR faces in the shade.
            var sun = 0.0;
            if shares.direct > 0.0 {
                sun = sun_visible(in.world_position.xyz, vertex.world_normal) * shares.direct;
            }
            lit = out.color.rgb * (day * (0.45 * shares.ambient + 0.55 * sun) + night * shares.ambient);
        }
    }
    // Warm diffuse block light remains visible in shadow and passes through the usual fog and
    // water optics. Water faces keep the model water was tuned under; see `water_light`.
    let albedo = pbr_input.material.base_color.rgb;
    // The cascade maps handle close edits. Mountain silhouettes still block
    // the beam when the ridgeline lies well beyond the loaded voxel circle.
    if lights.n_directional_lights > 0u && sky > 0.1 && in.uv_b.y != 0.0 {
        let sun = lights.directional_lights[0].direction_to_light;
        let view_z = (view.view_from_world * in.world_position).z;
        let visibility = terrain_visibility(in.world_position.xyz, sun, beyond_shadows(view_z));
        let beam = 0.27 + 0.54 * max(0.0, dot(vertex.world_normal, sun));
        lit *= 1.0 - (1.0 - visibility) * beam * sky;
    }
    // An up-sun cloud can shade a clear valley. Fully sheltered fragments
    // have zero direct contribution and can skip every projection sample.
    if lights.n_directional_lights > 0u && sky > 0.0 {
        let sun = lights.directional_lights[0].direction_to_light;
        let cover = cloud_shadow(in.world_position.xyz, sun);
        let direct = 0.34 + 0.66 * max(0.0, dot(vertex.world_normal, sun));
        lit *= mix(vec3(1.0), vec3(cover, cover, mix(cover, 1.0, 0.14)), direct * sky);
    }
    if sky_light.air.w > 0.0 && !water {
        // The upper faces darken with wetness, retaining a cool grazing sheen.
        let glancing = pow(1.0 - saturate(dot(pbr_input.V, vertex.world_normal)), 4.0);
        lit = lit * (1.0 - wet * 0.22) + vec3(0.065, 0.085, 0.11) * (wet * glancing * sky_light.daylight);
    }
    if water {
        out.color = vec4(water_light(lit, albedo, sky, block_light, exposure_scale), out.color.a);
        @if(VOXEL_BLEND) {
            if churn > 0.0 {
                // Bubbles scatter diffuse sky and lamp light from all directions.
                // Composite their coverage once, independent of the slope's PBR lobe.
                let white = water_light(FOAM * sky_light.light, FOAM, sky, block_light, 1.0) * exposure_scale;
                let alpha = mix(out.color.a, 1.0, churn);
                out.color = vec4(mix(out.color.rgb * out.color.a, white, churn) / alpha, alpha);
                foam = max(foam, churn);
            }
        }
    } else {
        var lamp = vec3(0.0);
        var visibility = vec2(1.0);
        @if(VOXEL_HELD_LIGHT || VOXEL_COLORED_LIGHT) {
            visibility = local_visibility(in.world_position, vertex.world_normal, in.position.xy, pbr_input.is_orthographic);
        }
        // Most daylit faces have no block light, and skip its color.
        if block_light > 0.0 {
            var lamp_color = LAMP_COLOR;
            @if(VOXEL_COLORED_LIGHT) {
                lamp_color = block_light_color(in.world_position.xyz, vertex.world_normal);
            }
            lamp = lamp_color * (block_light * block_light * visibility.x);
        }
        @if(VOXEL_HELD_LIGHT) {
            lamp += held_lamp(in.world_position.xyz) * visibility.y;
        }
        if detailed {
            lamp *= lamp_dim(sky, sky_light.daylight);
            out.color = vec4(illuminate_cell(lit, albedo, shares, lamp, exposure_scale), out.color.a);
        } else {
            out.color = vec4(lit * (sky * sky) + albedo * lamp * exposure_scale, out.color.a);
        }
    }
    // Bright texels of an emissive layer add their own light, fading in above the threshold so
    // darker parts of the same texture stay unlit.
    @if(VOXEL_EMISSION) {
        // Most faces do not glow; they skip the unpacking along with the rest.
        if in.emission != 0u {
            let emission = unpack2x16float(in.emission);
            let brightest = max(texel.r, max(texel.g, texel.b));
            let mask = smoothstep(emission.y, emission.y + EMISSION_FADE, brightest);
            out.color = vec4(out.color.rgb + pbr_input.material.base_color.rgb * (emission.x * mask * exposure_scale), out.color.a);
        }
    }
    out.color = main_pass_post_lighting_processing(pbr_input, out.color);
    // Bed light an opaque water surface adds after fog; see `WaterShade`.
    var water_bed = vec3(0.0);
    var opaque_water = false;
    @if(VOXEL_BLEND) {
        out.color = surface_color(view, in.world_position.xyz, out.color);
        // The front side of a water face faces the air.
        if is_front && water {
            let shade = water_above(out.color, in.position, in.world_position.xyz, vertex.world_normal, sky, block_light, exposure_scale, foam, below, current, in.still_layer < 0);
            out.color = shade.surface;
            water_bed = shade.bed;
            opaque_water = shade.opaque;
        }
    }
    // Last, so water seen through the air fades with the terrain around it.
    out.color = apply_fog(out.color, in.world_position.xyz, sky, block_light, exposure_scale);
    // The scene copy's bed was fogged when the opaque pass drew it, so it joins after the
    // surface's fog, exactly as blending would add the fogged bed behind the surface.
    if opaque_water {
        out.color = vec4(out.color.rgb * out.color.a + water_bed, 1.0);
    }
    return out;
}
