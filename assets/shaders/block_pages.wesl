// Resolve animation in logical space: the next frame can start a new physical page.
const MILLIS_PER_SECOND: f32 = 1000.0;

// Bevy exposes seconds, while an animation entry stores [frame count, milliseconds].
fn frame_layer(base: u32, anim: vec2<u32>, seconds: f32) -> u32 {
    let frame = u32(seconds * MILLIS_PER_SECOND) / max(anim.y, 1u) % max(anim.x, 1u);
    return base + frame;
}

// Return the grid cell and array slice. Only overflow pages occupy the second binding.
fn page_address(layer: u32, capacity: u32, side: u32) -> vec3<u32> {
    let page = max(layer / capacity, 1u) - 1u;
    return vec3(page % side, page / side, layer % capacity);
}

// Preserve the original mip footprint across repeats and across nonuniform page choices.
fn sample_block(first: texture_2d_array<f32>, rest: texture_2d_array<f32>, filtering: sampler,
                layer: u32, uv: vec2<f32>, dx: vec2<f32>, dy: vec2<f32>) -> vec4<f32> {
    let capacity = textureNumLayers(first);
    if layer < capacity {
        return textureSampleGrad(first, filtering, uv, i32(layer), dx, dy);
    }
    let side = textureDimensions(rest).x / textureDimensions(first).x;
    let address = page_address(layer, capacity, side);
    let scale = 1.0 / f32(side);
    let local = (vec2<f32>(address.xy) + fract(uv)) * scale;
    return textureSampleGrad(rest, filtering, local, i32(address.z), dx * scale, dy * scale);
}

// Integer lookups use the selected mip's cell extent, down to one texel for landmarks.
fn load_block(first: texture_2d_array<f32>, rest: texture_2d_array<f32>,
              layer: u32, pixel: vec2<i32>, level: i32) -> vec4<f32> {
    let capacity = textureNumLayers(first);
    if layer < capacity {
        return textureLoad(first, pixel, i32(layer), level);
    }
    let cell = textureDimensions(first, level);
    let side = textureDimensions(rest, level).x / cell.x;
    let address = page_address(layer, capacity, side);
    return textureLoad(rest, pixel + vec2<i32>(address.xy * cell), i32(address.z), level);
}
