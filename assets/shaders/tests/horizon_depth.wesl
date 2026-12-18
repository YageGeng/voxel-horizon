// Read the main depth attachment before any samples are resolved.
@if(MULTISAMPLED)
@group(0) @binding(0) var depth: texture_depth_multisampled_2d;
@else
@group(0) @binding(0) var depth: texture_depth_2d;
@group(0) @binding(1) var<storage, read_write> samples: vec4<f32>;

// Preserve the exact reverse-Z bits at the center of the flat proxy pair.
@compute @workgroup_size(1)
fn read_depth() {
    let p = vec2<i32>(textureDimensions(depth) / 2u);
    @if(MULTISAMPLED) {
        samples = vec4(textureLoad(depth, p, 0), textureLoad(depth, p, 1),
            textureLoad(depth, p, 2), textureLoad(depth, p, 3));
    } @else {
        samples = vec4(textureLoad(depth, p, 0));
    }
}
