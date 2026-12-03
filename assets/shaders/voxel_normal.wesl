// A zero normal encodes a tilted face. Evaluate derivatives before any divergent discard.
fn surface_normal(normal: vec3<f32>, position: vec3<f32>, front: bool) -> vec3<f32> {
    let dx = dpdx(position);
    let dy = dpdy(position);
    if dot(normal, normal) >= 0.25 {
        return normal;
    }
    // Screen Y increases downwards. Reverse the cross product to recover the front winding.
    let facing = normalize(cross(dy, dx));
    return select(-facing, facing, front);
}
