// Linear-light equivalents of the water color sRGB(0.10, 0.42, 0.51).
import bevy_render::view::View;

const WATER_COLOR = vec3(0.01002, 0.14732, 0.22341);

// Beer-Lambert transmission through a distance measured in block units.
fn transmission(path: f32) -> f32 {
    return exp(-0.075 * path);
}

// Orthographic rays start on the camera plane at the fragment's lateral offset.
fn ray_origin(camera: View, end: vec3<f32>) -> vec3<f32> {
    if camera.clip_from_view[3][3] == 1.0 {
        let axis = normalize(camera.world_from_view[2].xyz);
        return end - axis * dot(end - camera.world_position, axis);
    }
    return camera.world_position;
}
