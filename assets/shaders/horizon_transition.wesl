import bevy_pbr::render::mesh_view_bindings::view;
import bevy_pbr::render::view_transformations::frag_coord_to_ndc;
import super::terrain_shadow::relief;

// EdgeLayers also marks the last three quarters of a chunk for clipping.
const EDGE_WIDTH: f32 = 24.0;

// Signed distance inside the opaque voxel boundary, shared by depth, color and silhouettes.
fn voxel_margin(point: vec3<f32>, radius: f32, inset: f32) -> f32 {
    // Untagged meshes and orthographic shadow views retain the full surface.
    if radius < 4.0 {
        return EDGE_WIDTH;
    }
    // Match mesh_distance. The inset covers the two chunk half-diagonals
    // even when the eye and the visible point are at opposite corners.
    let end = (radius - 1.5) * 32.0 - inset;
    let margin = end - distance(point.xz, view.world_position.xz);
    if margin <= 0.0 || margin >= EDGE_WIDTH {
        return margin;
    }
    // A vertical cut can retire an entire trunk or wall in a single frame.
    // Keep the terrain steps and missing height-map texels on the plain circle.
    let ground = relief(point.xz).x;
    if ground < -256.0 {
        return margin;
    }
    // Tilt the sweep so a whole horizontal branch never switches together.
    // Reverse every four blocks to keep even tall towers inside the band.
    let height = point.y + dot(point.xz, vec2(0.25, -0.25));
    let sweep = abs(fract(height / 8.0 + 0.5) - 0.5) * 2.0;
    return margin - EDGE_WIDTH * sweep * smoothstep(2.0, 4.0, point.y - ground);
}

// Intersect the same pixel-center ray with the flat block plane in all three passes.
// Interpolating a large near quad and its tiled landmark independently can straddle zero.
fn face_margin(pixel: vec4<f32>, point: vec3<f32>, normal: vec3<f32>, plane: f32, radius: f32) -> f32 {
    if radius < 4.0 {
        return EDGE_WIDTH;
    }
    // At reverse-Z infinity the homogeneous world position is a direction. This includes
    // projection jitter without subtracting two large, independently rounded world positions.
    let ray = (view.world_from_clip * vec4(frag_coord_to_ndc(pixel).xy, 0.0, 1.0)).xyz;
    let slope = dot(ray, round(abs(normal)));
    if abs(slope) < 1e-7 || view.clip_from_view[3].w != 0.0 {
        // Tilted cutouts have no axis plane. Keep their original geometric cut.
        return voxel_margin(point, radius, 0.0);
    }
    let hit = view.world_position + ray * (plane / slope);
    return voxel_margin(hit, radius, 0.0);
}
