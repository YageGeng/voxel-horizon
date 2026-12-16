//! Validate the bundled UV atlas, bone bindings, numeric motion and foot contact without Bevy.

use glam::{Mat4, UVec2, Vec3};
use std::{collections::HashSet, path::Path};
use voxel_ysm::{
    animation::{LoopMode, NumericClips},
    geometry::Geometry,
    pose::Pose,
};

/// Accumulate the exact parent-first skin matrices and find the lowest animated foot vertex.
fn contact(geometry: &Geometry, pose: &Pose) -> f32 {
    let skeleton = &geometry.skeleton;
    let mut global = Vec::new();
    for (i, bone) in skeleton.bones.iter().enumerate() {
        let (t, r, s) = pose.local(skeleton, i as u16);
        let local = Mat4::from_scale_rotation_translation(s, r, t);
        let parent = bone.parent.map_or(Mat4::IDENTITY, |j| {
            *global.get(usize::from(j)).expect("parent before child")
        });
        let transform = parent * local;
        assert!(transform.is_finite() && transform.determinant() > 0.);
        global.push(transform);
    }
    let mut lowest = f32::INFINITY;
    for (raw, &joint) in
        geometry.mesh.positions.iter().zip(&geometry.mesh.joints)
    {
        let bone = skeleton.bones.get(usize::from(joint)).expect("bound joint");
        let point = global
            .get(usize::from(joint))
            .expect("posed joint")
            .transform_point3(Vec3::from(*raw) - bone.pivot);
        assert!(
            point.is_finite()
                && point.x.abs() < 1.6
                && point.z.abs() < 2.
                && point.y < 2.7
        );
        if ["fore_", "hind_", "leg_", "shin_"]
            .iter()
            .any(|prefix| bone.name.starts_with(prefix))
        {
            lowest = lowest.min(point.y * 16.);
        }
    }
    lowest
}

/// Check all 456 quads and 22 clips at authored scale, including the gait's stance phase.
#[test]
fn approved_wildlife_geometry_and_numeric_motion() {
    let root =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/wildlife");
    let mut count = 0;
    for (name, bones, boxes) in [
        ("sailbuck", 17, 38),
        ("hazelcurl", 13, 18),
        ("reedheron", 16, 20),
    ] {
        let dir = root.join(name);
        let raw = std::fs::read(dir.join("body.geo.json")).unwrap();
        let geometry = Geometry::parse(&raw).expect("authored geometry");
        let skeleton = &geometry.skeleton;
        let mesh = &geometry.mesh;
        assert_eq!(geometry.texture_size, UVec2::new(256, 128));
        assert_eq!(skeleton.bones.len(), bones);
        assert_eq!(mesh.indices.len(), boxes * 36);
        assert_eq!(mesh.positions.len(), boxes * 24);
        assert_eq!(mesh.positions.len(), mesh.joints.len());
        let mut names = HashSet::new();
        for (i, bone) in skeleton.bones.iter().enumerate() {
            assert!(names.insert(&bone.name));
            assert_eq!(bone.parent.is_none(), i == 0);
            assert!(bone.parent.is_none_or(|parent| usize::from(parent) < i));
        }
        assert!(mesh.joints.iter().all(|&joint| usize::from(joint) < bones));
        assert!(mesh.positions.iter().all(|p| p[1] >= -1e-6));
        assert!(contact(&geometry, &Pose::rest(bones)).abs() < 1e-5);
        let mut occupied = HashSet::new();
        for rect in mesh.uvs.as_chunks::<4>().0 {
            let mut lo = UVec2::MAX;
            let mut hi = UVec2::ZERO;
            for uv in rect {
                let at =
                    glam::Vec2::from(*uv) * geometry.texture_size.as_vec2();
                assert!(at.abs_diff_eq(at.round(), 1e-4));
                lo = lo.min(at.as_uvec2());
                hi = hi.max(at.as_uvec2());
            }
            assert!(
                lo.cmpgt(UVec2::ZERO).all()
                    && hi.cmplt(geometry.texture_size).all()
                    && lo.cmplt(hi).all()
            );
            for x in lo.x - 1..=hi.x {
                for y in lo.y - 1..=hi.y {
                    assert!(occupied.insert((x, y)), "overlap {name} {x} {y}");
                }
            }
        }
        let raw = std::fs::read(dir.join("motion.animation.json")).unwrap();
        let clips = NumericClips::parse(&raw, skeleton)
            .expect("all named numeric tracks");
        let file: serde_json::Value = serde_json::from_slice(&raw).unwrap();
        let entries = file["animations"].as_object().unwrap();
        assert_eq!(entries.len(), if name == "reedheron" { 8 } else { 7 });
        let mut pose = Pose::default();
        for (clip, body) in entries {
            // Sampling exactly at loop length wraps to zero. Compare the authored endpoints too.
            for channels in body["bones"].as_object().unwrap().values() {
                for keys in channels.as_object().unwrap().values() {
                    let mut ordered: Vec<_> = keys
                        .as_object()
                        .unwrap()
                        .iter()
                        .map(|(time, value)| {
                            (time.parse::<f32>().unwrap(), value)
                        })
                        .collect();
                    ordered.sort_by(|a, b| a.0.total_cmp(&b.0));
                    assert_eq!(
                        ordered.first().map(|entry| entry.1),
                        ordered.last().map(|entry| entry.1),
                        "{name}/{clip} authored seam"
                    );
                }
            }
            count += 1;
            let (length, mode) = clips.timing(clip).expect("valid motion");
            assert_eq!(
                mode,
                if clip == "eat" {
                    LoopMode::Once
                } else {
                    LoopMode::Loop
                }
            );
            clips.sample(clip, 0., &mut pose);
            let first = pose.clone();
            let mut worst = 0.0_f32;
            for frame in 0..=(length * 60.).ceil() as i32 {
                clips.sample(clip, frame as f32 / 60., &mut pose);
                let height = contact(&geometry, &pose);
                worst = worst.max(height.abs());
            }
            println!(
                "{name}/{clip} maximum lowest-foot deviation {worst:.4} model units"
            );
            if clip != "recover" {
                assert!(worst <= 0.5, "{name}/{clip}: {worst}");
            }
            clips.sample(clip, length, &mut pose);
            assert_eq!(first, pose, "{name}/{clip} seam");
        }
        let broken = String::from_utf8(raw).unwrap().replacen(
            "\"head\"",
            "\"missing_bone\"",
            1,
        );
        assert!(NumericClips::parse(broken.as_bytes(), skeleton).is_err());
        // A named bone alone cannot satisfy the strict numeric animation contract.
        for invalid in [
            serde_json::json!({"head": {}}),
            serde_json::json!({"head": {"rotation": {}}}),
        ] {
            let mut empty = file.clone();
            empty["animations"]["eat"]["bones"] = invalid;
            assert!(
                NumericClips::parse(
                    &serde_json::to_vec(&empty).unwrap(),
                    skeleton
                )
                .is_err(),
                "{name} accepted a required clip with no usable keys"
            );
        }
    }
    assert_eq!(count, 22);
}
