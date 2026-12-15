// Recover a tilted face's normal from the same world-space gradients used by water.
fn surface_normal(normal: vec3<f32>, dx: vec3<f32>, dy: vec3<f32>, front: bool) -> vec3<f32> {
    if dot(normal, normal) >= 0.25 {
        return normal;
    }
    // Screen Y increases downwards. Reverse the cross product to recover the front winding.
    let facing = normalize(cross(dy, dx));
    return select(-facing, facing, front);
}
