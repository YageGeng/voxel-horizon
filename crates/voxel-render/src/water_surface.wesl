// Both water passes integrate the same disjoint, illuminated intervals up to the visible surface.
import bevy_render::view::View;
import super::cell_light::relative_exposure;
import super::water_optics::{ray_origin, transmission, water_scatter, water_tint};

struct Node {
    low: vec3<f32>,
    link: u32,
    high: vec3<f32>,
    tag: u32,
}
struct WaterScene {
    enabled: u32,
    count: u32,
    uniform_light: u32,
    nodes: array<Node>,
}
@group(constants::MATERIAL_BIND_GROUP) @binding(constants::WATER_SCENE_BINDING)
var<storage, read> scene: WaterScene;

// Leaf codes store the two incident light channels plus one.
fn scatter_color(code: u32, tint: vec3<f32>) -> vec3<f32> {
    let bits = code - 1u;
    return water_scatter(tint, f32(15u - (bits >> 4u)) / 15.0, f32(bits & 15u) / 15.0);
}

// Uniform nodes use escape links. In mixed scenes a branch packs its right child and split axis.
const BRANCH = 512u;

struct WaterRay {
    eye: vec3<f32>,
    inverse: vec3<f32>,
    parallel: vec3<bool>,
}

// Length inside the finite segment, in ray parameters. Shared faces belong to one side only.
fn interval_length(ray: WaterRay, node: Node) -> f32 {
    let a = (node.low - ray.eye) * ray.inverse;
    let b = (node.high - ray.eye) * ray.inverse;
    // Perspective rays almost always cross all three slab planes. The orthographic
    // and axis-aligned cases still enforce half-open bounds on parallel axes.
    if !any(ray.parallel) {
        let lo = min(a, b);
        let hi = max(a, b);
        return max(
                0.0,
                min(1.0, min(hi.x, min(hi.y, hi.z))) - max(0.0, max(lo.x, max(lo.y, lo.z))),
            );
    }
    let lo = select(min(a, b), vec3(0.0), ray.parallel);
    let hi = select(max(a, b), vec3(1.0), ray.parallel);
    let enter = max(0.0, max(lo.x, max(lo.y, lo.z)));
    let exit = min(1.0, min(hi.x, min(hi.y, hi.z)));
    let outside = any(ray.parallel & ((ray.eye < node.low) | (ray.eye >= node.high)));
    return select(max(0.0, exit - enter), 0.0, outside);
}

// A uniform scattering color commutes; accumulate optical depth with compact escape links.
fn uniform_overlay(ray: WaterRay, distance: f32, tint: vec3<f32>) -> vec4<f32> {
    var wet = 0.0;
    var i = 0u;
    while i < scene.count {
        let node = scene.nodes[i];
        let span = interval_length(ray, node);
        if span == 0.0 {
            i = node.link;
            continue;
        }
        if node.tag != 0u {
            wet += span;
        }
        i++;
    }
    let alpha = 1.0 - transmission(distance * wet);
    return vec4(alpha * scatter_color(scene.uniform_light, tint), alpha);
}

// Spatial splits guarantee the near subtree finishes before the far one starts.
// Follow parent links on return, so a ray of any depth never restarts at the root.
// All water along the ray takes the tint of the biome around the eye.
fn water_overlay(eye: vec3<f32>, segment: vec3<f32>) -> vec4<f32> {
    if scene.count == 0u {
        return vec4(0.0);
    }
    let parallel = segment == vec3(0.0);
    let ray = WaterRay(eye, 1.0 / select(segment, vec3(1.0), parallel), parallel);
    let distance = length(segment);
    let tint = water_tint(eye.xz);
    if scene.uniform_light != 0u {
        return uniform_overlay(ray, distance, tint);
    }
    let negative = segment < vec3(0.0);
    var scatter = vec3(0.0);
    var through = 1.0;
    var i = 0u;
    loop {
        let node = scene.nodes[i];
        let span = interval_length(ray, node);
        if span > 0.0 {
            if node.tag >= BRANCH {
                let right = (node.tag - BRANCH) >> 2u;
                i = select(i + 1u, right, negative[node.tag & 3u]);
                continue;
            }
            let t = transmission(distance * span);
            scatter += through * (1.0 - t) * scatter_color(node.tag, tint);
            through *= t;
            if through < 0.0001 {
                break;
            }
        }
        var parent = node.link;
        loop {
            if i == 0u {
                return vec4(scatter, 1.0 - through);
            }
            let branch = scene.nodes[parent];
            let right = (branch.tag - BRANCH) >> 2u;
            let reverse = negative[branch.tag & 3u];
            if i == select(parent + 1u, right, reverse) {
                i = select(right, parent + 1u, reverse);
                break;
            }
            i = parent;
            parent = branch.link;
        }
    }
    return vec4(scatter, 1.0 - through);
}

// The water in front of `end`, exposed for `camera`. Geometry admitted by a negative
// orthographic near plane can lie behind the eye.
fn surface_overlay(camera: View, end: vec3<f32>) -> vec4<f32> {
    let eye = ray_origin(camera, end);
    let segment = end - eye;
    if camera.clip_from_view[3][3] == 1.0 && dot(segment, camera.world_from_view[2].xyz) >= 0.0 {
        return vec4(0.0);
    }
    return exposed(camera, water_overlay(eye, segment));
}

// Blended surfaces retain their own alpha and attenuate only their incoming color.
fn surface_color(camera: View, end: vec3<f32>, color: vec4<f32>) -> vec4<f32> {
    if scene.enabled == 0u || scene.count == 0u {
        return color;
    }
    let overlay = surface_overlay(camera, end);
    return vec4(color.rgb * (1.0 - overlay.a) + overlay.rgb, color.a);
}

// Scales an overlay's scattered light, computed at EV 13, to `camera`'s exposure.
fn exposed(camera: View, overlay: vec4<f32>) -> vec4<f32> {
    return vec4(overlay.rgb * relative_exposure(camera.exposure), overlay.a);
}

// A sky pixel has no depth. Extend its ray past the root bounds of the finite water scene.
fn sky_distance(eye: vec3<f32>) -> f32 {
    if scene.count == 0u {
        return 0.0;
    }
    let root = scene.nodes[0];
    return length(max(abs(root.low - eye), abs(root.high - eye))) + 1.0;
}
