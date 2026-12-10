// One step of the colored light flood, after Complementary's colored lighting: every cell of
// the window around the eye takes its source's light, nothing where it stops light, or the
// light of its six neighbors spread out, which fades by about half per cell. The volume
// wraps around world coordinates, so the window moves without moving data; neighbors past
// the window count as dark, never as the far side of the volume. Only the listed chunks
// flood; the rest keep their settled light. Texture axes are world x, z, y.

// Mirrors `FloodParams` in voxel-render.
struct FloodParams {
    window_min: vec3<i32>,
    clear: u32,
    window_size: vec3<u32>,
    extent: vec3<u32>,
}

@group(0) @binding(0) var occupancy: texture_3d<u32>;
@group(0) @binding(1) var light_in: texture_3d<f32>;
@group(0) @binding(2) var light_out: texture_storage_3d<rgba16float, write>;
@group(0) @binding(3) var<storage, read> palette: array<vec4<f32>>;
@group(0) @binding(4) var<uniform> params: FloodParams;
// The lowest cell of each flooding chunk, relative to the window; one stack of workgroups
// along z per chunk.
@group(0) @binding(5) var<storage, read> chunks: array<vec4<i32>>;

// Cells per chunk edge.
const CHUNK: u32 = 32u;

// Complementary's divisor of the neighbors' sum: a little more than six, so light fades.
const SPREAD: f32 = 6.42;

// The texel of window-relative cell `cell`.
fn texel(cell: vec3<i32>) -> vec3<i32> {
    let extent = vec3<i32>(params.extent);
    return ((params.window_min + cell) % extent + extent) % extent;
}

// The light of window-relative cell `cell`, dark past the window.
fn neighbor(cell: vec3<i32>) -> vec3<f32> {
    if any(cell < vec3(0)) || any(cell >= vec3<i32>(params.window_size)) {
        return vec3(0.0);
    }
    return textureLoad(light_in, texel(cell), 0).rgb;
}

@compute @workgroup_size(8, 8, 8)
fn flood(@builtin(global_invocation_id) id: vec3<u32>) {
    let cell = chunks[id.z / CHUNK].xyz + vec3<i32>(vec3(id.xy, id.z % CHUNK));
    let at = texel(cell);
    let code = textureLoad(occupancy, at, 0).r;
    var light = vec3(0.0);
    if code >= 2u {
        light = palette[min(code - 2u, arrayLength(&palette) - 1u)].rgb;
    } else if code == 0u && params.clear == 0u {
        light = (neighbor(cell + vec3(1, 0, 0)) + neighbor(cell - vec3(1, 0, 0))
            + neighbor(cell + vec3(0, 1, 0)) + neighbor(cell - vec3(0, 1, 0))
            + neighbor(cell + vec3(0, 0, 1)) + neighbor(cell - vec3(0, 0, 1))) / SPREAD;
    }
    textureStore(light_out, at, vec4(light, 1.0));
}
