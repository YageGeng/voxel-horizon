// A travelling gust and its weaker crosswind ripple use the same world
// coordinates and clock for crossed foliage and volumetric plants.
fn gust(root: vec2<f32>, velocity: vec2<f32>, phase: f32, lean: f32) -> vec2<f32> {
    let wind = velocity / (1.0 + 0.065 * length(velocity));
    let wave = dot(root, vec2(0.41, 0.32)) + 3.0 * phase;
    let ripple = dot(root, vec2(-1.49, 0.88)) - 7.0 * phase;
    return wind * (lean + 0.009 * sin(wave))
        + vec2(-wind.y, wind.x) * (0.005 * sin(ripple));
}
