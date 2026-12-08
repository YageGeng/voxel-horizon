import super::biome_grid::biome_uv;

// Grass, foliage and water colors around the streaming anchor (`BiomeMap`) on the grid of
// `biome_grid.wesl`. Unwritten texels are transparent.
// Terrain materials and the underwater pass bind the map at the same slots.
@group(constants::MATERIAL_BIND_GROUP) @binding(105)
var biome_map: texture_2d_array<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(106)
var biome_sampler: sampler;

// Linear color of the `BiomeTint` code `tint` at block column `xz`, transparent where the
// map has none yet.
fn biome_color(xz: vec2<f32>, tint: u32) -> vec4<f32> {
    return textureSampleLevel(biome_map, biome_sampler, biome_uv(xz), i32(tint - 1u), 0.0);
}
