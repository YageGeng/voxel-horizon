// Sky visibility attenuates the sunlit surface. Block light adds warm diffuse light even in shadow.
fn illuminate_cell(sunlit: vec3<f32>, albedo: vec3<f32>, sky: f32, lamp: f32) -> vec3<f32> {
    return sunlit * (sky * sky) + albedo * vec3(1.0, 0.73, 0.40) * lamp * lamp;
}
