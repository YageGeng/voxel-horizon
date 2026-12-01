// Use the available one-sided slope when the other neighbor has mixed geometry.
fn optical_kink(center: vec4<f32>, a: vec4<f32>, b: vec4<f32>) -> bool {
    if a.a < 0.0 {
        return b.a < 0.0 || any(abs(center - b) > vec4(0.008));
    }
    if b.a < 0.0 {
        return any(abs(center - a) > vec4(0.008));
    }
    return any(abs(a + b - 2. * center) > vec4(0.016));
}

// A continuous depth surface can still cross a waterline or a change in illumination.
// Compare adjacent center estimates before sharing. Re-evaluate viewport borders at sample rate.
fn smooth_overlay(pixel_overlay: texture_2d<f32>, p: vec2<i32>, viewport: vec4<f32>) -> vec4<f32> {
    let lo = vec2<i32>(viewport.xy);
    let hi = lo + vec2<i32>(viewport.zw) - 1;
    let center = textureLoad(pixel_overlay, p, 0);
    if center.a < 0.0 || any(p <= lo) || any(p >= hi) {
        return vec4(0., 0., 0., -1.);
    }
    let left = textureLoad(pixel_overlay, p - vec2(1, 0), 0);
    let right = textureLoad(pixel_overlay, p + vec2(1, 0), 0);
    let up = textureLoad(pixel_overlay, p - vec2(0, 1), 0);
    let down = textureLoad(pixel_overlay, p + vec2(0, 1), 0);
    // A locally linear gradient averages back to its center on resolve. Reject a kink or a depth edge.
    if optical_kink(center, left, right) || optical_kink(center, up, down) {
        return vec4(0., 0., 0., -1.);
    }
    // An optical corner may cover one sample while missing all four axial neighbors.
    let nw = textureLoad(pixel_overlay, p + vec2(-1, -1), 0);
    let se = textureLoad(pixel_overlay, p + vec2(1, 1), 0);
    let ne = textureLoad(pixel_overlay, p + vec2(1, -1), 0);
    let sw = textureLoad(pixel_overlay, p + vec2(-1, 1), 0);
    if optical_kink(center, nw, se) || optical_kink(center, ne, sw) {
        return vec4(0., 0., 0., -1.);
    }
    return center;
}
