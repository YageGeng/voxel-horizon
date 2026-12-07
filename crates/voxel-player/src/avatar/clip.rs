//! Converts shape-file animations into Bevy animation clips, one track per joint.

use bevy::animation::{AnimationTargetId, animated_field};
use bevy::curve::UnevenSampleAutoCurve;
use bevy::prelude::*;
use typed_builder::TypedBuilder;

use super::shape::{AnimationFile, BodyGroup, ElementFile, ShapeFile};

/// Frames per second of shape-file animations.
pub(super) const FPS: f32 = 30.;

/// One element of the shape as an animation target.
#[derive(Clone, Debug, TypedBuilder)]
pub(super) struct JointEntry {
    /// The element name.
    pub name: String,
    /// The names from `root` down to this element.
    pub path: Vec<Name>,
    /// The animation target id derived from `path`.
    pub target: AnimationTargetId,
    /// The independently animated part it belongs to, inherited from its parent unless the
    /// shape file starts a group here; `None` for `root`.
    #[builder(default)]
    pub group: Option<BodyGroup>,
    /// Its share of the view's pitch, if it takes one.
    #[builder(default)]
    pub view_pitch: Option<f32>,
    /// Hidden while the camera looks out through the eyes, itself or through an ancestor.
    #[builder(default)]
    pub hidden_in_first_person: bool,
    /// Its box, around its pivot; `None` for a bare joint.
    #[builder(default)]
    pub mesh: Option<Mesh>,
    /// Its rest transform on its parent.
    pub rest: Transform,
    /// The parent's index in the table.
    #[builder(default)]
    pub parent: Option<usize>,
}

/// Every element of a shape in depth-first order, parents before children.
#[derive(Clone, Debug, Default)]
pub(super) struct JointTable(pub Vec<JointEntry>);

impl From<&ShapeFile> for JointTable {
    /// Flattens the element tree, baking each element's mesh on the way.
    fn from(shape: &ShapeFile) -> Self {
        let mut table = Self::default();
        table.extend(&shape.elements, None, shape.texture_size());
        table
    }
}

impl JointTable {
    /// Appends `elements`, hanging from `parent` (its table index and file), and their
    /// descendants; a child joins its parent's group and first-person hiding unless the shape
    /// file says otherwise. `texture` is the atlas size the faces' UVs refer to.
    fn extend(
        &mut self,
        elements: &[ElementFile],
        parent: Option<(usize, &ElementFile)>,
        texture: Vec2,
    ) {
        for element in elements {
            let above = parent.and_then(|(i, _)| self.0.get(i));
            let mut path = above.map_or_else(Vec::new, |p| p.path.clone());
            path.push(Name::new(element.name.clone()));
            let group = element.group.or(above.and_then(|p| p.group));
            let hidden = element.hidden_in_first_person
                || above.is_some_and(|p| p.hidden_in_first_person);
            self.0.push(
                JointEntry::builder()
                    .name(element.name.clone())
                    .target(AnimationTargetId::from_names(path.iter()))
                    .group(group)
                    .view_pitch(element.view_pitch)
                    .hidden_in_first_person(hidden)
                    .mesh(element.mesh(texture))
                    .path(path)
                    .rest(element.rest(parent.map(|(_, file)| file)))
                    .parent(parent.map(|(i, _)| i))
                    .build(),
            );
            let index = self.0.len() - 1;
            self.extend(&element.children, Some((index, element)), texture);
        }
    }

    /// Samples `animation` into one track per joint of every group it touches. A joint is
    /// interpolated only between the keyframes that name it and holds its first and last
    /// values outside them; joints of a touched group that it never names hold their rest
    /// pose, so every played group is fully reset each frame.
    pub(super) fn tracks(&self, animation: &AnimationFile) -> ClipTracks {
        let duration = animation.duration();
        // Each joint's keyed poses, gathered once.
        let keyed: Vec<Vec<(f32, Transform)>> = self
            .0
            .iter()
            .map(|entry| {
                animation
                    .keyframes
                    .iter()
                    .filter_map(|key| {
                        let pose = key.elements.get(&entry.name)?;
                        let posed = Transform {
                            translation: entry.rest.translation + pose.offset(),
                            rotation: entry.rest.rotation * pose.rotation(),
                            ..entry.rest
                        };
                        Some(((key.frame / FPS).clamp(0., duration), posed))
                    })
                    .collect()
            })
            .collect();
        let groups = self
            .0
            .iter()
            .zip(&keyed)
            .filter(|(_, keys)| !keys.is_empty())
            .filter_map(|(entry, _)| entry.group)
            .fold(0, |bits, group| bits | group.bit());
        let tracks = self
            .0
            .iter()
            .zip(keyed)
            .filter(|(entry, _)| {
                entry.group.is_some_and(|g| groups & g.bit() != 0)
            })
            .map(|(entry, mut samples)| {
                samples.dedup_by(|b, a| b.0 <= a.0);
                let first = samples.first().map_or(entry.rest, |s| s.1);
                let last = samples.last().map_or(entry.rest, |s| s.1);
                if samples.first().is_none_or(|s| s.0 > 0.) {
                    samples.insert(0, (0., first));
                }
                if samples.last().is_some_and(|s| s.0 < duration) {
                    samples.push((duration, last));
                }
                JointTrack::new(entry.target, samples)
            })
            .collect();
        ClipTracks {
            duration,
            groups,
            tracks,
        }
    }
}

/// One animation sampled per joint, before it becomes an [`AnimationClip`].
#[derive(Clone, Debug)]
pub(super) struct ClipTracks {
    /// Length in seconds.
    pub duration: f32,
    /// [`BodyGroup::bit`] of every group the animation drives.
    pub groups: u32,
    /// One track per joint of those groups.
    pub tracks: Vec<JointTrack>,
}

/// A joint's rotation and translation over the animation.
#[derive(Clone, Debug)]
pub(super) struct JointTrack {
    /// The animated joint.
    pub target: AnimationTargetId,
    /// Rotation on its parent, interpolated spherically.
    pub rotation: UnevenSampleAutoCurve<Quat>,
    /// Translation on its parent, interpolated linearly.
    pub translation: UnevenSampleAutoCurve<Vec3>,
}

impl JointTrack {
    /// Builds both curves from time-ordered poses; a single pose is held for the whole clip.
    fn new(
        target: AnimationTargetId,
        mut samples: Vec<(f32, Transform)>,
    ) -> Self {
        if let &[(time, pose)] = samples.as_slice() {
            samples.push((time + 1. / FPS, pose));
        }
        /// One channel of the poses as a curve.
        fn channel<T>(
            samples: &[(f32, Transform)],
            f: impl Fn(&Transform) -> T,
        ) -> UnevenSampleAutoCurve<T> {
            UnevenSampleAutoCurve::new(
                samples.iter().map(|(t, pose)| (*t, f(pose))),
            )
            .expect("at least two strictly increasing samples")
        }
        Self {
            target,
            rotation: channel(&samples, |t| t.rotation),
            translation: channel(&samples, |t| t.translation),
        }
    }
}

impl From<ClipTracks> for AnimationClip {
    /// Turns every track into rotation and translation curves on its target.
    fn from(tracks: ClipTracks) -> Self {
        let mut clip = AnimationClip::default();
        for track in tracks.tracks {
            clip.add_curve_to_target(
                track.target,
                AnimatableCurve::new(
                    animated_field!(Transform::rotation),
                    track.rotation,
                ),
            );
            clip.add_curve_to_target(
                track.target,
                AnimatableCurve::new(
                    animated_field!(Transform::translation),
                    track.translation,
                ),
            );
        }
        clip.set_duration(tracks.duration);
        clip
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::avatar::shape::{
        AnimationFile, ElementFile, ElementFrameFile, KeyframeFile, ShapeFile,
    };
    use crate::avatar::tests::shipped;
    use bevy::curve::Curve;
    use std::collections::BTreeMap;
    use std::f32::consts::FRAC_PI_2;

    /// The entry named `name`.
    fn get<'a>(table: &'a JointTable, name: &str) -> Option<&'a JointEntry> {
        table.0.iter().find(|entry| entry.name == name)
    }

    /// A bare element named `name` pivoting at `origin` with `children`.
    fn el(
        name: &str,
        origin: [f32; 3],
        children: Vec<ElementFile>,
    ) -> ElementFile {
        ElementFile::builder()
            .name(name.into())
            .from(origin)
            .to(origin)
            .rotation_origin(origin)
            .rotation_x(if name == "UpperArmR" { 10. } else { 0. })
            // Group roots, as the generator marks them.
            .group(match name {
                "LowerTorso" => Some(BodyGroup::Legs),
                "UpperTorso" => Some(BodyGroup::Torso),
                "UpperArmR" => Some(BodyGroup::ArmR),
                _ => None,
            })
            .children(children)
            .build()
    }

    /// A small body: a trunk, a head with hair, a right arm with a sleeve and a left leg.
    fn shape() -> ShapeFile {
        let arm = el(
            "UpperArmR",
            [5., 6., 0.],
            vec![
                el("LowerArmR", [0., -6., 0.], vec![]),
                el("SleeveR", [0., 0., 0.], vec![]),
            ],
        );
        let head = el(
            "Head",
            [0., 6., 0.],
            vec![el("HairTop", [0., 4., 0.], vec![])],
        );
        let chest = el("UpperTorso", [0., 3., 0.], vec![head, arm]);
        let leg = el(
            "UpperLegL",
            [-2., 0., 0.],
            vec![el("LowerLegL", [0., -7., 0.], vec![])],
        );
        let pelvis = el("LowerTorso", [0., 14., 0.], vec![chest, leg]);
        ShapeFile::builder()
            .texture_width(128.)
            .texture_height(128.)
            .eye([0., 26., -2.])
            .elements(vec![el("root", [8., 0., 8.], vec![pelvis])])
            .build()
    }

    /// An animation of `frames` frames whose keyframes turn `joint` about X.
    fn turn(joint: &str, frames: u32, keys: &[(f32, f32)]) -> AnimationFile {
        AnimationFile::builder()
            .code("test".into())
            .quantity_frames(frames)
            .keyframes(
                keys.iter()
                    .map(|&(frame, degrees)| KeyframeFile {
                        frame,
                        elements: BTreeMap::from([(
                            joint.to_owned(),
                            ElementFrameFile::builder()
                                .rotation_x(Some(degrees))
                                .build(),
                        )]),
                    })
                    .collect(),
            )
            .build()
    }

    /// The track for `joint` in `tracks`.
    fn track<'a>(
        table: &JointTable,
        tracks: &'a ClipTracks,
        joint: &str,
    ) -> Option<&'a JointTrack> {
        let target = get(table, joint).expect("joint").target;
        tracks.tracks.iter().find(|t| t.target == target)
    }

    /// A keyframe's pose is the rest rotation followed by the keyframe's delta.
    #[test]
    fn keyframe_samples_equal_rest_times_delta() {
        let table = JointTable::from(&shape());
        let tracks = table.tracks(&turn("UpperArmR", 30, &[(0., 90.)]));
        let rest = get(&table, "UpperArmR").unwrap().rest.rotation;
        let sampled = track(&table, &tracks, "UpperArmR")
            .unwrap()
            .rotation
            .sample_clamped(0.);
        assert!(
            sampled.angle_between(rest * Quat::from_rotation_x(FRAC_PI_2))
                < 1e-4
        );
    }

    /// Between two keyframes the rotation is spherically interpolated.
    #[test]
    fn midpoint_is_slerp() {
        let table = JointTable::from(&shape());
        let tracks =
            table.tracks(&turn("LowerArmR", 30, &[(0., 0.), (10., 90.)]));
        let at = track(&table, &tracks, "LowerArmR")
            .unwrap()
            .rotation
            .sample_clamped(5. / 30.);
        assert!(
            (at.angle_between(Quat::IDENTITY).to_degrees() - 45.).abs() < 0.1
        );
    }

    /// Only the touched groups get tracks, and their unnamed joints hold their rest pose.
    #[test]
    fn unmentioned_joints_hold_rest_within_touched_groups() {
        let table = JointTable::from(&shape());
        let tracks =
            table.tracks(&turn("LowerArmR", 30, &[(0., 0.), (10., 90.)]));
        assert_eq!(tracks.groups, BodyGroup::ArmR.bit());
        let upper = track(&table, &tracks, "UpperArmR").unwrap();
        let rest = get(&table, "UpperArmR").unwrap().rest;
        for t in [0., 0.5, 1.] {
            assert!(
                upper
                    .rotation
                    .sample_clamped(t)
                    .angle_between(rest.rotation)
                    < 1e-5
            );
            assert!(
                upper
                    .translation
                    .sample_clamped(t)
                    .abs_diff_eq(rest.translation, 1e-6)
            );
        }
        assert!(track(&table, &tracks, "Head").is_none());
        assert_eq!(tracks.duration, 1.);
    }

    /// Clothes and hair join the group of the limb or trunk they hang from; the shape file
    /// marks only each group's root.
    #[test]
    fn groups_follow_ancestry() {
        let table = JointTable::from(&shape());
        let group = |name| get(&table, name).unwrap().group;
        assert_eq!(group("SleeveR"), Some(BodyGroup::ArmR));
        assert_eq!(group("HairTop"), Some(BodyGroup::Torso));
        assert_eq!(group("LowerLegL"), Some(BodyGroup::Legs));
        assert_eq!(group("LowerTorso"), Some(BodyGroup::Legs));
        assert_eq!(group("root"), None);
    }

    /// Every joint's model-space transform at `time` seconds into `code`, with joints the
    /// animation does not drive at rest.
    fn posed(
        shape: &ShapeFile,
        table: &JointTable,
        code: &str,
        time: f32,
    ) -> Vec<Transform> {
        let animation = shape
            .animations
            .iter()
            .find(|a| a.code == code)
            .unwrap_or_else(|| panic!("{code}"));
        let tracks = table.tracks(animation);
        let mut world: Vec<Transform> = Vec::with_capacity(table.0.len());
        for entry in &table.0 {
            let local = tracks
                .tracks
                .iter()
                .find(|t| t.target == entry.target)
                .map_or(entry.rest, |t| Transform {
                    translation: t.translation.sample_clamped(time),
                    rotation: t.rotation.sample_clamped(time),
                    ..entry.rest
                });
            let parent = entry.parent.and_then(|p| world.get(p)).copied();
            world.push(parent.map_or(local, |p| p * local));
        }
        world
    }

    /// The right hand's (`ItemAnchor`'s) model-space transform at `phase` of `code`.
    fn hand(
        shape: &ShapeFile,
        table: &JointTable,
        code: &str,
        phase: f32,
    ) -> Transform {
        let duration = shape
            .animations
            .iter()
            .find(|a| a.code == code)
            .map(AnimationFile::duration)
            .unwrap();
        let index =
            table.0.iter().position(|e| e.name == "ItemAnchor").unwrap();
        posed(shape, table, code, phase * duration)[index]
    }

    /// Every animation the selection can name exists.
    #[test]
    fn every_animation_exists() {
        let codes: std::collections::BTreeSet<_> = shipped()
            .animations
            .iter()
            .map(|a| a.code.clone())
            .collect();
        let expected: std::collections::BTreeSet<_> = [
            "idle",
            "walk",
            "sprint",
            "jump",
            "fall",
            "land",
            "swim",
            "swimidle",
            "pickaxe",
            "axechop",
            "shoveldig",
            "breakhand",
            "helditemready",
            "holdblock",
            "placeblock",
            "interact",
        ]
        .map(String::from)
        .into();
        assert_eq!(codes, expected);
    }

    /// Keyframes only name elements of the shape.
    #[test]
    fn keyframes_name_known_joints() {
        let shape = shipped();
        let table = JointTable::from(&shape);
        for animation in &shape.animations {
            for key in &animation.keyframes {
                for name in key.elements.keys() {
                    assert!(
                        get(&table, name).is_some(),
                        "{} names {name}",
                        animation.code
                    );
                }
            }
        }
    }

    /// Movement drives every body group, so the view pitch never piles onto a stale pose.
    #[test]
    fn locomotion_drives_all_groups() {
        let shape = shipped();
        let table = JointTable::from(&shape);
        let all = BodyGroup::ALL.iter().fold(0, |bits, g| bits | g.bit());
        for animation in shape.animations.iter().filter(|a| {
            let base = a.code.as_str();
            [
                "idle", "walk", "sprint", "jump", "fall", "land", "swim",
                "swimidle",
            ]
            .contains(&base)
        }) {
            assert_eq!(
                table.tracks(animation).groups,
                all,
                "{}",
                animation.code
            );
        }
    }

    /// Each stroke comes down from its wind-up onto the impact at half the swing.
    #[test]
    fn strokes_come_down_onto_the_impact() {
        let shape = shipped();
        let table = JointTable::from(&shape);
        for code in ["pickaxe", "axechop", "shoveldig"] {
            let windup = hand(&shape, &table, code, 0.3).translation.y;
            let mid = hand(&shape, &table, code, 0.4).translation.y;
            let impact = hand(&shape, &table, code, 0.5).translation.y;
            assert!(windup - impact > 0.1, "{code}: {windup} -> {impact}");
            assert!(
                windup >= mid && mid >= impact,
                "{code}: {windup} {mid} {impact}"
            );
        }
    }

    /// Seen from the eyes at the default 45 degree view, the carried tool's head and the stroke
    /// at impact are on screen: first person looks at this same body.
    #[test]
    fn tool_heads_are_seen_from_the_eyes() {
        let shape = shipped();
        let table = JointTable::from(&shape);
        // The model's eyes, which the root sets on the camera.
        let eye = Vec3::from_array(shape.eye) / crate::avatar::shape::UNITS;
        // The tool head sits about 0.47 m up the haft, which leaves the fist along its -Z.
        let head = |code: &str, phase: f32| {
            hand(&shape, &table, code, phase)
                .transform_point(Vec3::NEG_Z * 0.47)
                - eye
        };
        let half_view = 22.5_f32.to_radians();
        for (code, phase) in [
            ("helditemready", 0.),
            ("pickaxe", 0.5),
            ("axechop", 0.5),
            ("shoveldig", 0.5),
        ] {
            let at = head(code, phase);
            let below = (-at.y).atan2(-at.z);
            assert!(at.z < 0., "{code}: {at}");
            assert!(
                below.abs() < half_view,
                "{code}: {:.1} degrees off centre",
                below.to_degrees()
            );
        }
    }
}
