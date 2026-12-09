//! Render scaling: the world renders into a smaller frame that a present camera scales up to
//! the original target.

use voxel_render::{ShaderOptions, ShaderProfile};

use super::*;

/// Linear RGB of the center pixel and the size of the image the view's target receives.
fn present(scene: &mut Scene, label: &str) -> (Vec3, UVec2) {
    let mut sample = (Vec3::ZERO, UVec2::ZERO);
    scene.readback(label, |_, image| {
        let center = image
            .get_color_at(View::CENTER, View::CENTER)
            .expect("center pixel")
            .to_linear()
            .to_vec3();
        sample = (center, image.size());
    });
    sample
}

/// Sets the render scale and returns the world camera's render size after a frame.
fn rescale(scene: &mut Scene, camera: Entity, scale: f32) -> Option<UVec2> {
    let world = scene.app.world_mut();
    world.resource_mut::<ShaderOptions>().post.render_scale = scale;
    scene.app.update();
    scene
        .app
        .world()
        .get::<Camera>(camera)
        .and_then(Camera::physical_target_size)
}

/// A half-scale frame presents at the target's full size, close to the native picture, and
/// the camera's render size follows the scale both ways within the frame it changes.
#[test]
#[ignore = "requires a graphics adapter; run with --ignored"]
fn scaled_frame_presents_at_target_size() {
    let mut scene = Scene::new(&[View::Dry], UVec2::splat(View::SIZE));
    let camera = scene.views.first().expect("dry camera").1;
    let mut options = ShaderProfile::Low.options();
    options.post.render_scale = 1.0;
    scene.app.insert_resource(options);
    let (native, size) = present(&mut scene, "native");
    assert_eq!(size, UVec2::splat(View::SIZE));
    let half = UVec2::splat(View::SIZE.div_ceil(2));
    assert_eq!(rescale(&mut scene, camera, 0.5), Some(half));
    let (scaled, size) = present(&mut scene, "half scale");
    assert_eq!(size, UVec2::splat(View::SIZE));
    assert!(scaled.abs_diff_eq(native, 0.05), "{scaled} vs {native}");
    assert_eq!(
        rescale(&mut scene, camera, 1.0),
        Some(UVec2::splat(View::SIZE))
    );
}

/// Moving between two scales below native rebuilds the frame, and the present camera shows
/// what the world renders into the rebuilt frame, not the old one.
#[test]
#[ignore = "requires a graphics adapter; run with --ignored"]
fn rescaled_frame_keeps_presenting_the_world() {
    let mut scene = Scene::new(&[View::Dry], UVec2::splat(View::SIZE));
    let camera = scene.views.first().expect("dry camera").1;
    let mut options = ShaderProfile::Low.options();
    options.post.render_scale = 0.75;
    scene.app.insert_resource(options);
    let before = present(&mut scene, "three quarters").0;
    rescale(&mut scene, camera, 0.5);
    // A green card fills the center after the switch.
    let world = scene.app.world_mut();
    let green = world.resource_mut::<Assets<StandardMaterial>>().add(
        StandardMaterial {
            base_color: Color::linear_rgb(0., 1., 0.),
            unlit: true,
            ..default()
        },
    );
    let card = world
        .resource_mut::<Assets<Mesh>>()
        .add(Cuboid::new(4., 4., 0.1));
    world.spawn((
        Mesh3d(card),
        MeshMaterial3d(green),
        Transform::from_xyz(0., 0., -1.),
    ));
    let after = present(&mut scene, "half scale with the card").0;
    // Tone mapping softens the pure green; it must still dominate where red did before.
    assert!(
        after.y > after.x + 0.3 && after.y > before.y + 0.2,
        "the present camera still shows {after} (before {before})"
    );
}
