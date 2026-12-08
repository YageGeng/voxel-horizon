// The texture's alpha is passed to the effect's opaque, masked or blended render phase.
let surface_texel = textureSample(material_texture_2, material_sampler_2, in.uv, i32(round(color.a)));
color = vec4<f32>(surface_texel.rgb * color.rgb, surface_texel.a);

// The full-screen water pass has already attenuated opaque surfaces. A blended chip
// integrates the same water hierarchy to its own fragment depth in this camera's pass.
@if(VOXEL_PARTICLE_SCENE && !OPAQUE && !USE_ALPHA_MASK) {
    let end = voxel_render::water_optics::surface_position(view, in.position.xy, in.position.z);
    color = voxel_render::water_surface::surface_color(view, end, color);
}
