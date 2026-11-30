// Intersect a blended fragment's finite sightline with the streamed water hierarchy.
import bevy_render::view::View;
import super::water_optics::{WATER_COLOR, ray_origin, transmission};

struct Node {
    low: vec3<f32>, escape: u32,
    high: vec3<f32>, leaf: u32,
}
struct WaterScene {
    enabled: u32, count: u32,
    nodes: array<Node>,
}
@group(constants::MATERIAL_BIND_GROUP) @binding(103) var<storage, read> scene: WaterScene;

// Parallel rays on a shared face belong to exactly one of the two half-open boxes.
fn surface_color(camera: View, end: vec3<f32>, color: vec4<f32>) -> vec4<f32> {
    if scene.enabled == 0u || scene.count == 0u { return color; }
    let eye = ray_origin(camera, end);
    let ray = end - eye;
    let parallel = ray == vec3(0.0);
    let inverse = 1.0 / select(ray, vec3(1.0), parallel);
    var fraction = 0.0;
    var i = 0u;
    while i < scene.count {
        let node = scene.nodes[i];
        let a = (node.low - eye) * inverse;
        let b = (node.high - eye) * inverse;
        let lo = select(min(a, b), vec3(0.0), parallel);
        let hi = select(max(a, b), vec3(1.0), parallel);
        let enter = max(0.0, max(lo.x, max(lo.y, lo.z)));
        let exit = min(1.0, min(hi.x, min(hi.y, hi.z)));
        if exit <= enter || any(parallel & ((eye < node.low) | (eye >= node.high))) {
            i = node.escape;
        } else {
            if node.leaf != 0u { fraction += exit - enter; }
            i++;
        }
    }
    return vec4(mix(WATER_COLOR, color.rgb, transmission(length(ray) * fraction)), color.a);
}
