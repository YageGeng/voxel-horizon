// The bed behind a water surface pixel, and its refraction: where in the copy of the opaque
// scene, taken before water draws, the surface finds the light that crosses it. Like
// Complementary's refraction, the offset shrinks with distance and vanishes in water too
// shallow to bend light visibly, and anything in front of the water or above it is never
// pulled into it.
import bevy_pbr::render::mesh_view_bindings::view;
import bevy_pbr::render::view_transformations::{frag_coord_to_ndc, position_ndc_to_world};
import voxel_render::water_optics::BOTTOMLESS;
@if(DEPTH_PREPASS)
import bevy_pbr::prepass::utils::prepass_depth;
@if(VIEW_TRANSMISSION_TEXTURE)
import bevy_pbr::render::mesh_view_bindings::view_transmission_texture;

// Screen offset, in viewport-normalized units at three blocks from the eye, per unit of
// ripple tilt.
const REFRACTION: f32 = 0.06;

// The bed behind a water surface pixel: its world point (far along the view ray for the
// sky) and the length of water the view ray crosses from the surface to it.
struct WaterBed {
    point: vec3<f32>,
    path: f32,
}

// The bed behind target pixel `pixel` of reverse-Z depth `depth`, under water whose surface
// lies `distance` from the eye.
fn bed_at(pixel: vec2<f32>, depth: f32, distance: f32) -> WaterBed {
    let ndc = frag_coord_to_ndc(vec4(pixel, 0.0, 1.0)).xy;
    // Reverse Z puts the sky at depth 0: the bed lies past the loaded world along the ray.
    if depth <= 0.0 {
        let far = position_ndc_to_world(vec3(ndc, 1e-6));
        let ray = normalize(far - view.world_position);
        return WaterBed(view.world_position + ray * BOTTOMLESS, BOTTOMLESS);
    }
    let point = position_ndc_to_world(vec3(ndc, depth));
    return WaterBed(point, max(length(point - view.world_position) - distance, 0.0));
}

// The bed straight behind the water surface fragment at `frag_coord`, `distance` from the
// eye, read once per fragment and shared by the foam, the transmission and the refraction.
// Without the depth prepass the bed is unknown and the water is treated as empty, so plain
// blending shows what lies behind it.
// shortcut: the path runs straight from the surface to the bed, so air the ray crosses in
// between, under a glass floor or past the side of a water step, counts as water; end the
// path at the water's lower bound if such scenes look too dark in play.
fn bed_behind(frag_coord: vec4<f32>, distance: f32) -> WaterBed {
    @if(DEPTH_PREPASS) {
        return bed_at(frag_coord.xy, prepass_depth(frag_coord, 0u), distance);
    }
    return WaterBed(view.world_position, 0.0);
}

// The bed light a water surface pixel reads: where to sample the scene copy, and the bed
// there.
struct RefractedBed {
    uv: vec2<f32>,
    bed: WaterBed,
}

// The bed seen through the surface pixel at `frag_coord`, at world `position` with flat face
// normal `normal` and rippled normal `rippled`, `distance` from the eye, where `straight` is
// the bed straight behind it.
@if(VIEW_TRANSMISSION_TEXTURE && DEPTH_PREPASS)
fn refracted_bed(
    frag_coord: vec4<f32>,
    position: vec3<f32>,
    rippled: vec3<f32>,
    normal: vec3<f32>,
    distance: f32,
    straight: WaterBed,
) -> RefractedBed {
    let size = vec2<f32>(textureDimensions(view_transmission_texture));
    let offset = (rippled - normal).xz
        * (REFRACTION / (3.0 + distance) * smoothstep(0.5, 1.5, straight.path));
    let bent = clamp(frag_coord.xy + offset * size, vec2(0.5), size - 0.5);
    let depth = prepass_depth(vec4(bent, 0.0, 0.0), 0u);
    // Reverse Z: a larger depth is nearer than the surface.
    if depth <= frag_coord.z {
        let bed = bed_at(bent, depth, distance);
        if bed.point.y <= position.y {
            return RefractedBed(bent / size, bed);
        }
    }
    return RefractedBed(frag_coord.xy / size, straight);
}
