// Grass, foliage and water colors around the streaming anchor (`BiomeMap`), one texel every
// BIOME_SPACING blocks on a wrapping BIOME_SIZE grid. Unwritten texels are transparent.
// Terrain materials and the underwater pass bind the map at the same slots.
@group(constants::MATERIAL_BIND_GROUP) @binding(105)
var biome_map: texture_2d_array<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(106)
var biome_sampler: sampler;

// Must match `BiomeMap::SPACING` and `BiomeMap::SIZE`.
const BIOME_SPACING: f32 = 4.0;
const BIOME_SIZE: f32 = 256.0;

// Linear color of the `BiomeTint` code `tint` at block column `xz`, transparent where the
// map has none yet.
fn biome_color(xz: vec2<f32>, tint: u32) -> vec4<f32> {
    let uv = (xz / BIOME_SPACING + 0.5) / BIOME_SIZE;
    return textureSampleLevel(biome_map, biome_sampler, uv, i32(tint - 1u), 0.0);
}
