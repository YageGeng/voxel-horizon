// Resolve a material role through a biome ID. Both loads are exact, including
// at a biome boundary inside a merged face and across the negative wrap seam.
fn biome_swatch(ids: texture_2d<f32>, palette: texture_2d<f32>, xz: vec2<f32>, role: u32) -> vec4<f32> {
    let mask = vec2<i32>(textureDimensions(ids)) - vec2<i32>(1);
    let cell = vec2<i32>(floor(xz)) & mask;
    let row = i32(round(textureLoad(ids, cell, 0).r * 255.0));
    return textureLoad(palette, vec2<i32>(i32(role) - 1, row), 0);
}
