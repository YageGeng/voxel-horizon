// Motion vectors as Bevy's prepass writes them, shared by the item prepass and the terrain
// motion pass so temporal anti-aliasing reads both alike.

// The screen-space motion from a point's previous unjittered clip position to its current
// one: offsets in UV units (clip space spans 2, and V points down where clip Y points up).
fn screen_motion(current: vec4<f32>, previous: vec4<f32>) -> vec2<f32> {
    return (current.xy / current.w - previous.xy / previous.w) * vec2(0.5, -0.5);
}
