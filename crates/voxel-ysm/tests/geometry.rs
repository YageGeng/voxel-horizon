//! Bedrock geometry converted the way YSM's `GeoBuilder` does.

use glam::{EulerRot, Mat4, Quat, Vec2, Vec3};
use voxel_ysm::geometry::{Geometry, GeometryError};

/// A geometry file holding `bones` (a JSON array) on a 64×64 texture.
fn file(bones: &str) -> Vec<u8> {
    format!(
        r#"{{"format_version":"1.12.0","minecraft:geometry":[{{
            "description":{{"identifier":"geometry.test","texture_width":64,"texture_height":64}},
            "bones":{bones}}}]}}"#
    )
    .into_bytes()
}

/// One bone holding one cube described by `cube` (a JSON object).
fn one_cube(cube: &str) -> Geometry {
    Geometry::parse(&file(&format!(
        r#"[{{"name":"body","pivot":[0,0,0],"cubes":[{cube}]}}]"#
    )))
    .expect("parses")
}

/// The UV rectangle (min, max) of the face whose normal is `normal`.
fn face_uv(geometry: &Geometry, normal: Vec3) -> (Vec2, Vec2) {
    let mesh = &geometry.mesh;
    let uvs: Vec<Vec2> = mesh
        .normals
        .iter()
        .zip(&mesh.uvs)
        .filter(|(n, _)| Vec3::from(**n).abs_diff_eq(normal, 1e-5))
        .map(|(_, uv)| Vec2::from(*uv))
        .collect();
    assert_eq!(uvs.len(), 4, "one quad faces {normal}");
    let min = uvs.iter().fold(Vec2::MAX, |a, &b| a.min(b));
    let max = uvs.iter().fold(Vec2::MIN, |a, &b| a.max(b));
    (min, max)
}

/// Asserts a UV rectangle in texels of a 64×64 texture.
fn assert_rect(rect: (Vec2, Vec2), min: [f32; 2], max: [f32; 2]) {
    let texel = |v: [f32; 2]| Vec2::from(v) / 64.;
    assert!(rect.0.abs_diff_eq(texel(min), 1e-6), "{rect:?} min {min:?}");
    assert!(rect.1.abs_diff_eq(texel(max), 1e-6), "{rect:?} max {max:?}");
}

/// Box UV puts each face where Bedrock's layout says, sizes x=2, y=3, z=4.
#[test]
fn box_uv_faces_follow_the_bedrock_layout() {
    let g = one_cube(r#"{"origin":[0,0,0],"size":[2,3,4],"uv":[0,0]}"#);
    assert_rect(face_uv(&g, Vec3::NEG_Z), [4., 4.], [6., 7.]);
    assert_rect(face_uv(&g, Vec3::Z), [10., 4.], [12., 7.]);
    assert_rect(face_uv(&g, Vec3::X), [0., 4.], [4., 7.]);
    assert_rect(face_uv(&g, Vec3::NEG_X), [6., 4.], [10., 7.]);
    assert_rect(face_uv(&g, Vec3::Y), [4., 0.], [6., 4.]);
    assert_rect(face_uv(&g, Vec3::NEG_Y), [6., 0.], [8., 4.]);
    assert_eq!(g.mesh.indices.len(), 36);
}

/// A mirrored cube takes the east face's art on its west side and vice versa.
#[test]
fn mirror_swaps_east_and_west() {
    let g = one_cube(
        r#"{"origin":[0,0,0],"size":[2,3,4],"uv":[0,0],"mirror":true}"#,
    );
    assert_rect(face_uv(&g, Vec3::NEG_X), [0., 4.], [4., 7.]);
    assert_rect(face_uv(&g, Vec3::X), [6., 4.], [10., 7.]);
}

/// A cube turns about its own pivot by (-rx, -ry, +rz), Z·Y·X.
#[test]
fn cube_rotation_turns_about_its_pivot() {
    let g = one_cube(
        r#"{"origin":[0,0,0],"size":[2,3,4],"uv":[0,0],"pivot":[1,0,0],"rotation":[10,90,20]}"#,
    );
    let pivot = Vec3::new(-1., 0., 0.) / 16.;
    let turn = Quat::from_euler(
        EulerRot::ZYX,
        20f32.to_radians(),
        -90f32.to_radians(),
        -10f32.to_radians(),
    );
    // The unrotated corner nearest the origin, X negated as YSM does.
    let corner = Vec3::new(-2., 0., 0.) / 16.;
    let expected = pivot + turn * (corner - pivot);
    assert!(
        g.mesh
            .positions
            .iter()
            .any(|&p| Vec3::from(p).abs_diff_eq(expected, 1e-5)),
        "no vertex at {expected}"
    );
}

/// After conversion the right arm is on +X and the face looks along -Z, as Bevy expects.
#[test]
fn right_arm_is_on_plus_x_and_face_points_minus_z() {
    let g = Geometry::parse(&file(
        r#"[{"name":"Head","pivot":[0,24,0],
              "cubes":[{"origin":[-4,24,-4],"size":[8,8,8],"uv":[0,0]}]},
            {"name":"RightArm","pivot":[-5,22,0]}]"#,
    ))
    .expect("parses");
    let arm = g.skeleton.find("rightarm").expect("found by any case");
    assert!(g.skeleton.bones[usize::from(arm)].pivot.x > 0.);
    // The skin's face is the 8×8 square at (8, 8).
    assert_rect(face_uv(&g, Vec3::NEG_Z), [8., 8.], [16., 16.]);
}

/// Every face winds counter-clockwise seen from outside, so Bevy's back-face culling keeps
/// it.
#[test]
fn faces_wind_outward() {
    let g = one_cube(r#"{"origin":[0,0,0],"size":[2,3,4],"uv":[0,0]}"#);
    let mesh = &g.mesh;
    for triangle in mesh.indices.chunks(3) {
        let [a, b, c] =
            [0, 1, 2].map(|i| Vec3::from(mesh.positions[triangle[i] as usize]));
        let normal = Vec3::from(mesh.normals[triangle[0] as usize]);
        assert!((b - a).cross(c - a).dot(normal) > 0., "{triangle:?}");
    }
}

/// Bones come parents first; a bone names its parent by index.
#[test]
fn parents_come_before_children() {
    let g = Geometry::parse(&file(
        r#"[{"name":"child","parent":"root","pivot":[1,2,3],"rotation":[10,20,30]},
            {"name":"root","pivot":[0,0,0]}]"#,
    ))
    .expect("parses");
    let bones = &g.skeleton.bones;
    assert_eq!(bones[0].name, "root");
    assert_eq!(bones[1].parent, Some(0));
    assert!(
        bones[1]
            .pivot
            .abs_diff_eq(Vec3::new(-1., 2., 3.) / 16., 1e-6)
    );
    let expected = Vec3::new(-10f32, -20., 30.).map(f32::to_radians);
    assert!(bones[1].rotation.abs_diff_eq(expected, 1e-6));
}

/// Skinning maps a vertex through `T(-pivot)` into its bone's frame.
#[test]
fn inverse_binds_move_pivots_to_the_origin() {
    let g = Geometry::parse(&file(r#"[{"name":"a","pivot":[16,0,0]}]"#))
        .expect("parses");
    assert_eq!(
        g.skeleton.inverse_binds(),
        vec![Mat4::from_translation(Vec3::new(1., 0., 0.))]
    );
}

/// A parent nothing defines is an error naming both bones.
#[test]
fn missing_parent_is_an_error() {
    let error = Geometry::parse(&file(r#"[{"name":"a","parent":"ghost"}]"#))
        .expect_err("rejected");
    assert!(matches!(
        error,
        GeometryError::MissingParent { ref bone, ref parent }
            if bone == "a" && parent == "ghost"
    ));
}

/// Bones that are their own ancestors are an error.
#[test]
fn parent_cycle_is_an_error() {
    let error = Geometry::parse(&file(
        r#"[{"name":"a","parent":"b"},{"name":"b","parent":"a"}]"#,
    ))
    .expect_err("rejected");
    assert!(matches!(error, GeometryError::Cycle { .. }));
}

/// Inflating grows a cube on every side.
#[test]
fn inflate_grows_the_cube() {
    let g = one_cube(
        r#"{"origin":[0,0,0],"size":[2,3,4],"uv":[0,0],"inflate":0.5}"#,
    );
    let positions = g.mesh.positions.iter().map(|&p| Vec3::from(p));
    let min = positions.clone().fold(Vec3::MAX, Vec3::min);
    let max = positions.fold(Vec3::MIN, Vec3::max);
    assert!((max - min).abs_diff_eq(Vec3::new(3., 4., 5.) / 16., 1e-6));
}

/// Per-face UV reads each face's own rectangle and skips faces it leaves out.
#[test]
fn per_face_uv_reads_each_face() {
    let g = one_cube(
        r#"{"origin":[0,0,0],"size":[2,3,4],
            "uv":{"north":{"uv":[1,2],"uv_size":[3,4]},"up":{"uv":[5,6],"uv_size":[2,-2]}}}"#,
    );
    assert_rect(face_uv(&g, Vec3::NEG_Z), [1., 2.], [4., 6.]);
    assert_rect(face_uv(&g, Vec3::Y), [5., 4.], [7., 6.]);
    assert_eq!(g.mesh.indices.len(), 12);
}
