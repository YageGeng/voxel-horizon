import voxel_render::water_sharing::smooth_overlay;

@group(0) @binding(0)
var depth: texture_depth_multisampled_2d;
@group(0) @binding(1)
var estimates: texture_2d<f32>;
@group(0) @binding(2)
var<storage, read_write> total: array<atomic<u32>, 2>;
var<workgroup> equal: atomic<u32>;
var<workgroup> reused: atomic<u32>;

// Each workgroup contributes one global increment per counter.
@compute @workgroup_size(8, 8)
fn count(@builtin(global_invocation_id) p: vec3<u32>, @builtin(local_invocation_index) lane: u32) {
    if all(p.xy < textureDimensions(depth)) {
        let xy = vec2<i32>(p.xy);
        let viewport = vec4(0., 0., vec2<f32>(textureDimensions(depth)));
        if smooth_overlay(estimates, xy, viewport).a >= 0. {
            atomicAdd(&reused, 1u);
        }
        let d = textureLoad(depth, xy, 0);
        if all(
                vec3(
                    textureLoad(depth, xy, 1),
                    textureLoad(depth, xy, 2),
                    textureLoad(depth, xy, 3),
                ) == vec3(d),
            ) {
            atomicAdd(&equal, 1u);
        }
    }
    workgroupBarrier();
    if lane == 0u {
        atomicAdd(&total[0], atomicLoad(&equal));
        atomicAdd(&total[1], atomicLoad(&reused));
    }
}
