// Ratio of a view's `exposure` to the exposure at EV 13, where the voxel light terms were tuned.
// Light the voxel shaders add outside Bevy's PBR, which already includes the exposure, scales
// by it so the whole scene brightens and darkens together.
fn relative_exposure(exposure: f32) -> f32 {
    return exposure * INVERSE_EV13_EXPOSURE;
}

// The reciprocal of Bevy's exposure 1 / (1.2 × 2^EV100) at EV 13, the base EV that
// `EyeAdaptation::BASE_EV` names on the Rust side; keep the two in step.
const INVERSE_EV13_EXPOSURE: f32 = 9830.4;

// The warm color block light lights cells with, before its level.
const LAMP_COLOR = vec3(1.0, 0.73, 0.40);

// Sky visibility attenuates the sunlit surface. Block light adds warm diffuse light even in
// shadow, scaled by `exposure_scale` from `relative_exposure`.
fn illuminate_cell(sunlit: vec3<f32>, albedo: vec3<f32>, sky: f32, lamp: f32, exposure_scale: f32) -> vec3<f32> {
    return sunlit * (sky * sky) + albedo * LAMP_COLOR * (lamp * lamp * exposure_scale);
}
