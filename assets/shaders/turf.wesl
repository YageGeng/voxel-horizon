// The content array owns the mapping. A missing variant aliases the plain
// layer, so optional pack art never changes the gameplay registry.
@group(constants::MATERIAL_BIND_GROUP) @binding(131)
var<uniform> turf_layers: vec4<u32>;

// Select the top at the absolute cell even within a single large greedy quad.
// Signed coordinates are bitcast deliberately to keep negative seams stable.
fn turf_layer(base: u32, world: vec3<f32>) -> u32 {
    if turf_layers.w == 0u || base != turf_layers.x {
        return base;
    }
    let cell = bitcast<vec3<u32>>(vec3<i32>(vec3(floor(world.x), round(world.y) - 1.0, floor(world.z))));
    var h = (cell.x * 0x8da6b343u) ^ (cell.y * 0xd8163841u) ^ (cell.z * 0xcb1ab31fu);
    h = (h ^ (h >> 16u)) * 0x7feb352du;
    h = (h ^ (h >> 15u)) * 0x846ca68bu;
    let roll = (h ^ (h >> 16u)) % 100u;
    return select(turf_layers.x, select(turf_layers.y, turf_layers.z, roll >= 85u), roll >= 60u);
}
