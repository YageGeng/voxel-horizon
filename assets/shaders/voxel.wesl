// Voxel forward fragment shader: samples the block texture array (with
// per-layer frame animation), hands the result to Bevy's PBR lighting and fogs it.

@if(VOXEL_BLEND)
import voxel_render::water_surface::surface_color;
@if(VOXEL_BLEND)
import super::water_above::water_above;
@if(VOXEL_BLEND)
import super::water_foam::{FOAM, foam_cover};
@if(VOXEL_BLEND)
import super::water_refraction::{WaterBed, bed_behind};
import voxel_render::water_optics::{sky_light, water_light};
import super::voxel_fog::apply_fog;
@if(VOXEL_CLASSIC)
import super::voxel_fog::fog;
@if(VOXEL_CLASSIC)
import voxel_render::classic::{classic_fog, classic_light, face_shade};
@if(VOXEL_FOLIAGE)
import super::voxel_foliage::foliage_backlight;
import super::voxel_io::VoxelOutput;
import voxel_render::voxel_biome::biome_color;
import super::voxel_normal::surface_normal;
import super::voxel_sun::{beyond_shadows, daylight, sun_visible};
import voxel_render::cell_light::{LAMP_COLOR, LightShares, illuminate_cell, lamp_dim, light_shares, relative_exposure};
@if(VOXEL_HELD_LIGHT)
import super::voxel_lamp::held_lamp;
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
// [frames, frame_ms] per array layer.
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

// Current frame of an animated layer from its [frames, frame_ms] entry.
fn animation_frame(anim: vec2<u32>) -> u32 {
    return (u32(globals.time * 1000.0) / max(anim.y, 1u)) % max(anim.x, 1u);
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

// Adapt the centroid-interpolated inputs to Bevy's standard PBR interface locally.
@fragment
fn fragment(in: VoxelOutput, @builtin(front_facing) is_front: bool) -> FragmentOutput {
    var vertex: VertexOutput;
    vertex.position = in.position;
    vertex.world_position = in.world_position;
    vertex.world_normal = surface_normal(in.world_normal, in.world_position.xyz, is_front);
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
    }
    var pbr_input = pbr_input_from_standard_material(vertex, is_front);
    @if(VOXEL_BLEND) {
        // Water faces take only the night ambient share that keeps their texture dimming
        // with the light the water scatters; daylight still lights them in full.
        if water {
            pbr_input.diffuse_occlusion *= sky_light.water_ambient;
        }
    }

    // UV_1.x is the base array layer; decompression and interpolation can
    // turn 3.0 into 2.9999, so round before truncating. Clamp so a bad
    // layer can never index past the animation table.
    var texel: vec4<f32>;
    @if(VOXEL_BLEND) {
        // Flowing water encodes its fluid array layer as -(layer + 1). Explicit gradients
        // keep both lookups valid inside a branch that varies per fragment.
        let ddx = dpdx(in.uv);
        let ddy = dpdy(in.uv);
        if in.uv_b.x < 0.0 {
            let base = min(u32(-in.uv_b.x - 0.5), arrayLength(&fluid_animations) - 1u);
            let layer = i32(base + animation_frame(fluid_animations[base]));
            texel = textureSampleGrad(fluid_array, block_sampler, in.uv, layer, ddx, ddy);
        } else {
            let base = min(u32(in.uv_b.x + 0.5), arrayLength(&animations) - 1u);
            let layer = i32(base + animation_frame(animations[base]));
            texel = textureSampleGrad(block_array, block_sampler, in.uv, layer, ddx, ddy);
        }
    } @else {
        let base = min(u32(in.uv_b.x + 0.5), arrayLength(&animations) - 1u);
        texel = textureSample(block_array, block_sampler, in.uv, i32(base + animation_frame(animations[base])));
    }

    // Both light channels are constant on a quad. Only corner AO interpolates within a packed level.
    var packed_light = abs(in.uv_b.y);
    if packed_light == 0.0 {
        // Shared item geometry receives its cell light from Bevy's per-instance mesh tag.
        packed_light = 2.0 * f32(get_tag(in.instance_index)) + 1.0;
    }
    let levels = floor(packed_light * 0.5);
    let sky_deficit = floor(levels / 16.0);
    let sky = 1.0 - sky_deficit / 15.0;
    let level = levels - 16.0 * sky_deficit;
    var modulation = vec3<f32>(packed_light - 2.0 * levels);
    var shaded = true;
    @if(VERTEX_COLORS) {
        // RGB carries paint, linearized per vertex; the fourth channel controls lighting independently of opacity.
        var pigment = in.color.rgb;
        if in.biome != 0u {
            // Integer wall planes belong to the block on their inner side.
            // Subtract a whole column only after rounding the normal axis;
            // sub-texel offsets disappear at distant world coordinates.
            let normal = in.world_normal.xz;
            let wall = round(in.world_position.xz) - step(vec2<f32>(0.5), normal);
            let cell = select(in.world_position.xz, wall, abs(normal) > vec2<f32>(0.999));
            let swatch = biome_color(cell, in.biome);
            pigment = mix(pigment, swatch.rgb, swatch.a);
        }
        // Earth shows beneath the grassy lip on steep banks. Derive its
        // irregular edge from the tile, so merged quads still repeat per cell.
        if in.color.a > 1.5 {
            let depth = fract(in.uv.y);
            let lip = 0.18 + 0.31 * texel.g;
            let soil = vec3<f32>(0.115, 0.069, 0.044) * (0.65 + 1.7 * pigment.g);
            let cover = 1.0 - smoothstep(lip - 0.06, lip + 0.06, depth);
            // Bottom faces stay bare soil even when the item tilts in the player's hand.
            pigment = mix(soil, pigment, select(cover, 0.0, in.color.a > 2.5));
        }
        modulation *= pigment;
        shaded = in.color.a > 0.5;
    }

    var surface = texel * vec4(modulation, 1.0);
    // The air side of water reads the bed behind it once, for its foam and its optics.
    // Shore foam is mixed in after the biome tint so it stays white, and lit with the texture.
    // Classic water has neither.
    var foam = 0.0;
    @if(VOXEL_BLEND)
    var below: WaterBed;
    @if(VOXEL_BLEND && !VOXEL_CLASSIC) {
        if is_front && water {
            below = bed_behind(in.position, length(view.world_position - in.world_position.xyz));
            foam = foam_cover(in.world_position.xyz, vertex.world_normal, below, sky);
            surface = vec4(mix(surface.rgb, FOAM, foam), mix(surface.a, 1.0, foam));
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
    var lit: vec3<f32>;
    if shaded {
        out.color = apply_pbr_lighting(pbr_input);
        lit = out.color.rgb;
        @if(VOXEL_FOLIAGE) {
            lit += foliage_backlight(pbr_input.material.base_color.rgb, in.world_position.xyz, pbr_input.N);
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
        let day = daylight(in.world_position.xyz) * exposure_scale;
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
    if water {
        out.color = vec4(water_light(lit, albedo, sky, block_light, exposure_scale), out.color.a);
    } else {
        var lamp = vec3(0.0);
        // Most daylit faces have no block light, and skip its color.
        if block_light > 0.0 {
            var lamp_color = LAMP_COLOR;
            @if(VOXEL_COLORED_LIGHT) {
                lamp_color = block_light_color(in.world_position.xyz, vertex.world_normal);
            }
            lamp = lamp_color * (block_light * block_light);
        }
        @if(VOXEL_HELD_LIGHT) {
            lamp += held_lamp(in.world_position.xyz);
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
            let shade = water_above(out.color, in.position, in.world_position.xyz, vertex.world_normal, sky, block_light, exposure_scale, foam, below);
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
