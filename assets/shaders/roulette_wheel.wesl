import bevy_ui_render::ui_vertex_output::UiVertexOutput;

struct RouletteWheelUniform {
    base_color: vec4<f32>,
    hover_color: vec4<f32>,
    active_color: vec4<f32>,
    hub_color: vec4<f32>,
    border_color: vec4<f32>,
    accent_color: vec4<f32>,
    // Sector count, hovered index (-1 for none), active index (-1 for none), inner radius ratio.
    params: vec4<f32>,
}

@group(1) @binding(0) var<uniform> material: RouletteWheelUniform;

const TAU: f32 = 6.283185307179586;

/// Draws anti-aliased wedges and a separate circular hub in physical pixel space.
@fragment
fn fragment(in: UiVertexOutput) -> @location(0) vec4<f32> {
    let pos = (in.uv - vec2(0.5)) * in.size;
    let r = length(pos);
    let side = min(in.size.x, in.size.y);
    let r_out = side * 0.49;
    let r_in = side * material.params.w;
    let hub_r = r_in - 3.5;
    // Match the radial transitions to the one-pixel rim and seam borders.
    let aa = max(0.5 * fwidth(r), 0.5);
    let hub_alpha = 1.0 - smoothstep(hub_r - aa, hub_r + aa, r);

    if hub_alpha > 0.0 {
        let edge = smoothstep(hub_r - 1.2 - 0.5, hub_r - 1.2 + 0.5, r);
        let fill = mix(material.hub_color.rgb, material.border_color.rgb, edge * material.border_color.a);
        return vec4(fill, material.hub_color.a * hub_alpha);
    }
    if r < r_in - aa || r > r_out + aa || material.params.x < 1.0 {
        return vec4(0.0);
    }

    // Zero is at 12 o'clock. Shift by half a sector to center sector zero there.
    var angle = atan2(pos.x, -pos.y);
    if angle < 0.0 {
        angle += TAU;
    }
    let count = max(material.params.x, 1.0);
    let sector_step = TAU / count;
    let half_step = 0.5 * sector_step;
    let shifted = (angle + half_step) % TAU;
    let idx = floor(shifted / sector_step);
    let local = shifted - (idx + 0.5) * sector_step;
    let dist_seam = (half_step - abs(local)) * r;
    let seam_alpha = select(1.0, smoothstep(1.0, 2.2, dist_seam), count >= 2.0);
    let ring_alpha = smoothstep(r_in - aa, r_in + aa, r)
        * (1.0 - smoothstep(r_out - aa, r_out + aa, r)) * seam_alpha;
    if ring_alpha <= 0.0 {
        return vec4(0.0);
    }

    let is_hovered = material.params.y >= 0.0 && abs(idx - material.params.y) < 0.5;
    let is_active = material.params.z >= 0.0 && abs(idx - material.params.z) < 0.5;
    let fill = select(select(material.base_color, material.active_color, is_active), material.hover_color, is_hovered);

    // Shade a narrow border inside each edge while keeping the surface's opacity.
    let rim = min(r - r_in, r_out - r);
    let seam = select(rim, dist_seam - 1.6, count >= 2.0);
    let edge = 1.0 - smoothstep(1.2 - 0.5, 1.2 + 0.5, min(rim, seam));
    var color = vec4(mix(fill.rgb, material.border_color.rgb, edge * material.border_color.a), fill.a);
    if is_hovered || is_active {
        let arc = smoothstep(r_out - 3.5 - 0.5, r_out - 3.5 + 0.5, r);
        color = mix(color, material.accent_color, arc);
    }
    return vec4(color.rgb, color.a * ring_alpha);
}
