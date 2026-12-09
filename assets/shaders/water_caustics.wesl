// Caustics: sunlight the rippled water surface focuses onto what lies under it. Bevy's
// shadow maps hold only depth, so instead of casting the surface's light through them, as
// Complementary does through its shadow color map, the pattern is read where the sunlight
// entered the water and scaled by the sun's visibility at the lit point. Shared by the water
// surface material, for the bed seen through it, and the underwater caustics pass.
import bevy_pbr::render::mesh_view_bindings::{globals, lights};
import voxel_render::water_normals::caustic_pattern;
import voxel_render::water_optics::transmission;
import super::voxel_sun::{daylight, sun_visible};

// Brightness of the brightest caustic lines over the light they fall on.
const CAUSTICS: f32 = 1.2;
// Smallest sine of the sun's height the slant of its path through the water allows.
const MIN_SUN_HEIGHT: f32 = 0.1;

// Relative brightening (about -0.07 to 1.1 per channel) of the light at world `point` under water whose
// surface lies at height `surface_y`, drawn at screen pixel `pixel`: the caustic pattern
// where the sunlight reaching `point` entered the water, weakened by the water it then
// crossed, zero in the sun's shadow, and following the daylight, which reddens at dusk and
// vanishes at night.
fn caustic_light(
    normals: texture_2d<f32>,
    normals_sampler: sampler,
    point: vec3<f32>,
    surface_y: f32,
    pixel: vec2<f32>,
) -> vec3<f32> {
    let depth = surface_y - point.y;
    if lights.n_directional_lights == 0u || depth <= 0.0 {
        return vec3(0.0);
    }
    let to_sun = lights.directional_lights[0].direction_to_light;
    if to_sun.y <= 0.0 {
        return vec3(0.0);
    }
    let slant = 1.0 / max(to_sun.y, MIN_SUN_HEIGHT);
    // Light that reaches deep beds is too weak to show a pattern; skip its lookups.
    let crossing = transmission(depth * slant);
    if crossing < 1e-3 {
        return vec3(0.0);
    }
    // Where the sunlight reaching the point crossed the surface.
    let entry = point + to_sun * (depth * slant);
    // Points inside the water have no face; bias the shadow lookup toward the sun.
    let visible = sun_visible(point, to_sun, pixel);
    let focus = caustic_pattern(normals, normals_sampler, entry.xz, globals.time);
    return daylight(point) * (CAUSTICS * focus * visible * crossing);
}
