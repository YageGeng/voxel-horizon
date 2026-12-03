// A skin fragment can obscure the eye-selected target in either third-person perspective.
import bevy_pbr::render::{
    forward_io::{FragmentOutput, VertexOutput},
    mesh_functions::get_tag,
    mesh_view_bindings::view,
    pbr_fragment::pbr_input_from_standard_material,
    pbr_functions::{apply_pbr_lighting, main_pass_post_lighting_processing}
};

// Use a fixed screen-door pattern at the edge so the opaque rig needs no blended draw.
@fragment
fn fragment(in: VertexOutput, @builtin(front_facing) is_front: bool) -> FragmentOutput {
    let pbr = pbr_input_from_standard_material(in, is_front);
    // Only world joints carry a packed aim point. The first-person arm always uses tag zero.
    let tag = get_tag(in.instance_index);
    if tag != 0u {
        let center = view.viewport.xy + unpack2x16unorm(tag) * view.viewport.zw;
        let offset = (in.position.xy - center) / min(view.viewport.z, view.viewport.w);
        let r2 = dot(offset, offset);
        if r2 < 0.045 * 0.045 {
            let pixel = vec2<u32>(in.position.xy);
            // A 2x2 Bayer tile leaves the center entirely clear at every resolution.
            let rank = 2u * ((pixel.x ^ pixel.y) & 1u) + (pixel.y & 1u);
            let opacity = smoothstep(0.026, 0.045, sqrt(r2));
            if opacity < (f32(rank) + 0.5) * 0.25 {
                discard;
            }
        }
    }
    var out: FragmentOutput;
    out.color = main_pass_post_lighting_processing(pbr, apply_pbr_lighting(pbr));
    return out;
}
