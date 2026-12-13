import super::biome_grid::biome_swatch;

// One ID per block column. The second texture contains the entire pack palette.
@group(constants::MATERIAL_BIND_GROUP) @binding(105)
var biome_map: texture_2d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(106)
var biome_palette: texture_2d<f32>;

// Row zero is transparent until the corresponding column arrives.
fn biome_color(xz: vec2<f32>, tint: u32) -> vec4<f32> {
    return biome_swatch(biome_map, biome_palette, xz, tint);
}
