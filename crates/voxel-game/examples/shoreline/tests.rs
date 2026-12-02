use super::*;
use bevy::ecs::system::RunSystemOnce;

/// The actual capture camera must frame the wet bed and the dry beach together.
#[test]
fn capture_camera_frames_both_sides_of_the_shore() {
    let mut world = World::new();
    world.init_resource::<Assets<Image>>();
    world
        .run_system_once(Scene::spawn.with_input(PathBuf::new()))
        .unwrap();
    let mut camera =
        world.query_filtered::<&Transform, With<StreamingAnchor>>();
    let view = camera.single(&world).unwrap().compute_affine().inverse();
    let half_height = (PerspectiveProjection::default().fov * 0.5).tan();
    for x in [-1153., -1146., -1134., -1133.] {
        let p = view.transform_point3(Vec3::new(x + 0.5, 48.5, -305.5));
        assert!(
            p.z < 0.
                && p.y.abs() < -p.z * half_height
                && p.x.abs() < -p.z * half_height * 16. / 9.,
            "shore sample at x={x} is outside the capture frustum: {p}"
        );
    }
}

/// The presence of water elsewhere cannot qualify an empty, dry or incorrectly layered capture site.
#[test]
fn water_pass_alone_cannot_qualify_the_transect() {
    let reference = |p: IVec3| {
        let (bed, ground) = match (p.x, p.z) {
            (-1153 | -1152, -306) => (43, "gravel"),
            (-1146, -306) => (45, "dirt"),
            (-1134, -306) => (47, "sand"),
            (-1133, -306) => (48, "sand"),
            _ => return None,
        };
        Some(if p.y <= bed {
            ground
        } else if p.y > 48 {
            "air"
        } else {
            "water"
        })
    };
    Coast::check_transect(reference).unwrap();
    for (cell, replacement) in [
        (IVec3::new(-1152, 43, -306), Some("sand")),
        (IVec3::new(-1146, 47, -306), None),
        (IVec3::new(-1134, 48, -306), Some("air")),
        (IVec3::new(-1133, 49, -306), Some("water")),
    ] {
        let result = Coast::check_transect(|p| {
            if p == cell { replacement } else { reference(p) }
        });
        assert!(result.is_err(), "accepted incorrect block at {cell}");
    }
}
