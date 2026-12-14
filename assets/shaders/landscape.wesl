// A stable value for a signed voxel address, independent of the ordering or
// dimensions of greedy quads. Bitcasting preserves entropy west of the origin.
fn grain(address: vec3<i32>) -> f32 {
    let p = bitcast<vec3<u32>>(address);
    var h = (p.x * 1597334677u) ^ (p.y * 3812015801u) ^ (p.z * 2798796415u);
    h = (h ^ (h >> 15u)) * 2246822519u;
    h = (h ^ (h >> 13u)) * 3266489917u;
    return f32(h >> 8u) * (1.0 / 16777216.0) - 0.5;
}

// Use a single color for all six sides. Staggered patches break up regular
// bands in cliffs and foliage without painting texture-scale noise on each face.
fn landscape_color(cell: vec3<f32>, pigment: vec3<f32>, vegetation: bool) -> vec3<f32> {
    let fine = grain(vec3<i32>(cell));
    let coarse = grain(vec3<i32>(floor((cell + vec3(0.0, 2.0, 1.0) + fine * 2.5) * 0.2)));
    let field = grain(vec3<i32>(floor((cell + coarse * 6.5) * (1.0 / 19.0))));
    let warmth = field * 0.26 + coarse * 0.19 + fine * 0.14;
    let value = select(0.64, 1.0, vegetation);
    let tone = vec3(1.0) + value * (vec3(0.91, 0.23, -0.64) * warmth
        + vec3(fine * 0.18 + coarse * 0.21 + field * 0.12));
    return pigment * tone;
}
