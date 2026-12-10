// Fog math shared by the voxel materials and the light shaft pass, free of bindings so each
// pipeline binds the fog buffer where its own layout has room.
import bevy_render::maths::PI;

// One exponential height layer: densest at and below `floor`, thinning by a factor of e
// every `height` blocks above it. Mirrors `HeightLayer` in voxel-render.
struct HeightLayer {
    density: f32,
    floor: f32,
    height: f32,
}

// Mirrors `TerrainFog` in voxel-render, field for field.
struct TerrainFog {
    border_start: f32,
    border_end: f32,
    haze: HeightLayer,
    mist: HeightLayer,
    cave: f32,
    underwater: f32,
}

// Extinction per block of `layer` at height `y`, capped at its floor's density.
fn layer_density(layer: HeightLayer, y: f32) -> f32 {
    return layer.density * min(exp((layer.floor - y) / layer.height), 1.0);
}

// Optical depth of `layer` along `ray` from `eye`. The density, exp(-(y - floor) / height),
// integrates in closed form; a level ray keeps the eye's density. Capping the mean at the
// floor's density stops it growing without bound in deep caves.
fn height_optical_depth(layer: HeightLayer, eye: vec3<f32>, ray: vec3<f32>) -> f32 {
    let rise = ray.y / layer.height;
    var mean = exp((layer.floor - eye.y) / layer.height);
    if abs(rise) > 1e-3 {
        mean *= (1.0 - exp(-rise)) / rise;
    }
    return layer.density * length(ray) * min(mean, 1.0);
}

// Share (0..1) of terrain at `horizontal` blocks from the eye that the border fog has faded
// out, easing in from the border's start to its end.
fn border_fade(fog: TerrainFog, horizontal: f32) -> f32 {
    let reach = saturate((horizontal - fog.border_start) / max(fog.border_end - fog.border_start, 1.0));
    return reach * reach * (3.0 - 2.0 * reach);
}

// Henyey-Greenstein phase function: the share of light scattered by `cos_theta` away from
// its direction, forward-peaked for positive `g`.
fn hg(cos_theta: f32, g: f32) -> f32 {
    let g2 = g * g;
    let denom = 1.0 + g2 - 2.0 * g * cos_theta;
    return (1.0 - g2) / (4.0 * PI * denom * sqrt(denom));
}
