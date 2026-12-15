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

// Held and dropped models are shared. Their physical owner chooses a stable
// one-based palette row, independent of the visible position of a fragment.
fn item_color(row: u32, role: u32) -> vec4<f32> {
    return textureLoad(biome_palette, vec2<i32>(i32(role) - 1, i32(row)), 0);
}

// Blend only eligible, exposed neighbours in a half-block strip centred on
// each seam. Palette samples are linear. At a corner, normalizing the valid
// weights gives the same result on both sides of an L-shaped boundary.
fn seam_color(cell: vec2<f32>, position: vec2<f32>, role: u32, neighbors: u32) -> vec4<f32> {
    let here = biome_color(cell, role);
    let offset = clamp(position - cell, vec2(0.0), vec2(1.0)) - vec2(0.5);
    let edge = max(abs(offset) - vec2(0.25), vec2(0.0)) * 2.0;
    if neighbors == 0u || here.a == 0.0 || all(edge == vec2(0.0)) {
        return here;
    }
    let dir = select(vec2(-1.0), vec2(1.0), offset > vec2(0.0));
    let east = u32(dir.x > 0.0);
    let south = u32(dir.y > 0.0);
    let weights = vec3(edge.x * (1.0 - edge.y), edge.y * (1.0 - edge.x), edge.x * edge.y);
    let steps = array(vec2(dir.x, 0.0), vec2(0.0, dir.y), dir);
    let flags = vec3(1u << east, 4u << south, 16u << (east + 2u * south));
    var sum = here * ((1.0 - edge.x) * (1.0 - edge.y));
    for (var i = 0u; i < 3u; i++) {
        if weights[i] > 0.0 && (neighbors & flags[i]) != 0u {
            sum += biome_color(cell + steps[i], role) * weights[i];
        }
    }
    return vec4(sum.rgb / sum.a, 1.0);
}
