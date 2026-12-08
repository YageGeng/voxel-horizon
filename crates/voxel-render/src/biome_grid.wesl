// The wrapping grid of `BiomeMap`: one texel every BIOME_SPACING blocks on a BIOME_SIZE square.
// It binds nothing, so particle shaders with their own map slot share it with the terrain.
// Must match `BiomeMap::SPACING` and `BiomeMap::SIZE`.
const BIOME_SPACING: f32 = 4.0;
const BIOME_SIZE: f32 = 256.0;

// Map coordinates of block column `xz`.
fn biome_uv(xz: vec2<f32>) -> vec2<f32> {
    return (xz / BIOME_SPACING + 0.5) / BIOME_SIZE;
}
