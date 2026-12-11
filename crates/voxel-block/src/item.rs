//! Baked item models: display poses and sprites extruded into thin slabs.

use glam::{EulerRot, Quat, UVec2, Vec2, Vec3};
use typed_builder::TypedBuilder;

use crate::{BakedFace, DisplayFile, Layer, TextureRef, TransformFile};

/// One display pose applied to a model centered on the origin: scale, then rotation, then
/// translation, as MC applies item transforms.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DisplayTransform {
    /// Offset in blocks.
    pub translation: Vec3,
    /// Orientation.
    pub rotation: Quat,
    /// Per-axis scale factor.
    pub scale: Vec3,
}

impl Default for DisplayTransform {
    /// The identity pose, used for contexts no model in the chain sets.
    fn default() -> Self {
        Self {
            translation: Vec3::ZERO,
            rotation: Quat::IDENTITY,
            scale: Vec3::ONE,
        }
    }
}

impl DisplayTransform {
    /// The same pose in the other hand: reflected across the body's YZ plane, so the X
    /// offset flips and turns about Y and Z reverse. Scale is unchanged.
    #[must_use]
    pub fn mirrored(self) -> Self {
        let [x, y, z, w] = self.rotation.to_array();
        Self {
            translation: self.translation * Vec3::new(-1., 1., 1.),
            rotation: Quat::from_xyzw(x, -y, -z, w),
            scale: self.scale,
        }
    }
}

impl From<&TransformFile> for DisplayTransform {
    /// Converts MC units: degrees about X, Y then Z, and translations in 1/16 block.
    fn from(file: &TransformFile) -> Self {
        let [x, y, z] = file.rotation.map(f32::to_radians);
        Self {
            translation: Vec3::from(file.translation) / 16.,
            rotation: Quat::from_euler(EulerRot::XYZ, x, y, z),
            scale: Vec3::from(file.scale),
        }
    }
}

/// Perspective from which a held item is viewed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DisplayView {
    /// Held in the local player's first-person view.
    FirstPerson,
    /// Held on the avatar's body, seen from outside.
    ThirdPerson,
}

/// Which hand holds an item for display selection.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DisplayHand {
    /// The main (right) hand.
    Right,
    /// The off (left) hand.
    Left,
}

/// Poses of an item in each context this engine draws.
#[derive(Clone, Copy, Debug, Default, PartialEq, TypedBuilder)]
pub struct ItemDisplay {
    /// Held in the avatar's right hand (`thirdperson_righthand`), seen from outside.
    #[builder(default)]
    pub third_person: DisplayTransform,
    /// Optional explicit left-hand pose (`thirdperson_lefthand`); mirrors `third_person`
    /// when unset.
    #[builder(default)]
    pub third_person_left: Option<DisplayTransform>,
    /// Held in the first-person arms' right hand (`firstperson_righthand`); the third-person
    /// pose when the model chain sets none.
    #[builder(default)]
    pub first_person: DisplayTransform,
    /// Optional explicit first-person left-hand pose (`firstperson_lefthand`); mirrors
    /// `first_person` when unset.
    #[builder(default)]
    pub first_person_left: Option<DisplayTransform>,
    /// Dropped on the ground, relative to the drop's own size.
    #[builder(default)]
    pub ground: DisplayTransform,
    /// Inventory icon of an element model, seen from the front.
    #[builder(default)]
    pub gui: DisplayTransform,
}

impl ItemDisplay {
    /// Resolves the pose for one hand in first or third person, falling back to a mirrored
    /// right-hand pose when no explicit left-hand override is authored.
    #[must_use]
    pub fn hand_pose(
        self,
        view: DisplayView,
        hand: DisplayHand,
    ) -> DisplayTransform {
        let (right, left) = match view {
            DisplayView::FirstPerson => {
                (self.first_person, self.first_person_left)
            },
            DisplayView::ThirdPerson => {
                (self.third_person, self.third_person_left)
            },
        };
        match hand {
            DisplayHand::Right => right,
            DisplayHand::Left => left.unwrap_or_else(|| right.mirrored()),
        }
    }
}

impl From<DisplayFile> for ItemDisplay {
    /// Converts each context a model chain sets; unset contexts keep the identity pose.
    fn from(file: DisplayFile) -> Self {
        let pose = |context: Option<TransformFile>| {
            context.as_ref().map(DisplayTransform::from)
        };
        let third_person = pose(file.thirdperson_righthand).unwrap_or_default();
        let third_person_left = pose(file.thirdperson_lefthand);
        let first_person_right = pose(file.firstperson_righthand);
        // Inherit the third-person left-hand pose only when first-person right was also inherited.
        let inherited_left = if first_person_right.is_none() {
            third_person_left
        } else {
            None
        };
        let first_person_left =
            pose(file.firstperson_lefthand).or(inherited_left);
        Self::builder()
            .third_person(third_person)
            .third_person_left(third_person_left)
            .first_person(first_person_right.unwrap_or(third_person))
            .first_person_left(first_person_left)
            .ground(pose(file.ground).unwrap_or_default())
            .gui(pose(file.gui).unwrap_or_default())
            .build()
    }
}

/// Geometry and poses shared by an item's dropped and held models.
#[derive(Clone, Debug, PartialEq, TypedBuilder)]
pub struct ItemModel {
    /// Quads in cell units (`0..=1`).
    pub faces: Vec<BakedFace>,
    /// Render layer of every face.
    pub layer: Layer,
    /// Poses per context.
    pub display: ItemDisplay,
    /// Sprite of an extruded model, also its inventory icon; `None` for element models.
    #[builder(default)]
    pub sprite: Option<TextureRef>,
}

impl ItemModel {
    /// Depth of the slab's back face.
    const BACK: f32 = 7.5 / 16.;
    /// Depth of the slab's front face.
    const FRONT: f32 = 8.5 / 16.;

    /// Extrudes an `edge`×`edge` sprite into a slab one texel thick, as MC's
    /// `ItemModelGenerator` does. `opaque` takes texel coordinates from the image's top-left
    /// corner, x to the right and y downwards.
    #[must_use]
    pub fn generated(
        sprite: TextureRef,
        edge: u32,
        opaque: impl Fn(UVec2) -> bool,
        display: ItemDisplay,
    ) -> Self {
        let face = |corners: [Vec3; 4], uvs: [Vec2; 4], normal: Vec3| {
            BakedFace::builder()
                .corners(corners)
                .uvs(uvs)
                .normal(normal)
                .texture(sprite)
                .build()
        };
        let (back, front) = (Self::BACK, Self::FRONT);
        // Both broad faces show the image upright at the same model points, so the back
        // appears mirrored, as a sheet seen from behind.
        let mut faces = vec![
            face(
                [[0., 0.], [1., 0.], [1., 1.], [0., 1.]]
                    .map(|[x, y]| Vec3::new(x, y, front)),
                [Vec2::Y, Vec2::ONE, Vec2::X, Vec2::ZERO],
                Vec3::Z,
            ),
            face(
                [[1., 0.], [0., 0.], [0., 1.], [1., 1.]]
                    .map(|[x, y]| Vec3::new(x, y, back)),
                [Vec2::ONE, Vec2::Y, Vec2::ZERO, Vec2::X],
                -Vec3::Z,
            ),
        ];
        let size = edge as f32;
        let solid = |texel: UVec2, [dx, dy]: [i32; 2]| {
            let neighbour = texel
                .x
                .checked_add_signed(dx)
                .zip(texel.y.checked_add_signed(dy))
                .filter(|&(x, y)| x < edge && y < edge);
            neighbour.is_some_and(|(x, y)| opaque(UVec2::new(x, y)))
        };
        for texel in (0..edge * edge).map(|i| UVec2::new(i % edge, i / edge)) {
            if !opaque(texel) {
                continue;
            }
            // Image rows run downwards; model heights run upwards.
            let (x0, x1) = (texel.x as f32 / size, (texel.x + 1) as f32 / size);
            let (y0, y1) =
                (1. - (texel.y + 1) as f32 / size, 1. - texel.y as f32 / size);
            // Every corner samples the texel center, so a side shows one solid color.
            let center = [(texel.as_vec2() + 0.5) / size; 4];
            let sides = [
                (
                    [-1, 0],
                    -Vec3::X,
                    [
                        [x0, y0, back],
                        [x0, y0, front],
                        [x0, y1, front],
                        [x0, y1, back],
                    ],
                ),
                (
                    [1, 0],
                    Vec3::X,
                    [
                        [x1, y0, front],
                        [x1, y0, back],
                        [x1, y1, back],
                        [x1, y1, front],
                    ],
                ),
                (
                    [0, -1],
                    Vec3::Y,
                    [
                        [x0, y1, front],
                        [x1, y1, front],
                        [x1, y1, back],
                        [x0, y1, back],
                    ],
                ),
                (
                    [0, 1],
                    -Vec3::Y,
                    [
                        [x0, y0, back],
                        [x1, y0, back],
                        [x1, y0, front],
                        [x0, y0, front],
                    ],
                ),
            ];
            for (step, normal, corners) in sides {
                if !solid(texel, step) {
                    faces.push(face(corners.map(Vec3::from), center, normal));
                }
            }
        }
        Self::builder()
            .faces(faces)
            .layer(Layer::Cutout)
            .display(display)
            .sprite(Some(sprite))
            .build()
    }
}

#[cfg(test)]
mod tests {
    use std::f32::consts::FRAC_PI_2;

    use glam::{Quat, Vec2, Vec3};

    use super::*;

    /// A 2×1 bar at texels (3,4) and (4,4) of a 16-texel sprite.
    fn bar() -> ItemModel {
        ItemModel::generated(
            TextureRef { base_layer: 7 },
            16,
            |t| t.y == 4 && (3..=4).contains(&t.x),
            ItemDisplay::default(),
        )
    }

    /// Two broad faces plus one side for every texel edge on the outline.
    #[test]
    fn extruded_sprite_has_front_back_and_outline_sides() {
        let m = bar();
        assert_eq!(m.faces.len(), 2 + 6);
        assert_eq!(m.layer, Layer::Cutout);
        assert_eq!(m.sprite, Some(TextureRef { base_layer: 7 }));
        let front = m.faces.iter().find(|f| f.normal == Vec3::Z).unwrap();
        assert_eq!(front.corners.map(|c| c.z), [8.5 / 16.; 4]);
        assert_eq!(
            (front.corners[3], front.uvs[3]),
            (Vec3::new(0., 1., 8.5 / 16.), Vec2::ZERO)
        );
        assert_eq!(
            (front.corners[1], front.uvs[1]),
            (Vec3::new(1., 0., 8.5 / 16.), Vec2::ONE)
        );
        let back = m.faces.iter().find(|f| f.normal == -Vec3::Z).unwrap();
        assert_eq!(back.corners.map(|c| c.z), [7.5 / 16.; 4]);
    }

    /// Side faces show only the texel they border.
    #[test]
    fn side_faces_sample_their_own_texel() {
        let m = bar();
        let west = m.faces.iter().find(|f| f.normal == -Vec3::X).unwrap();
        assert_eq!(west.corners.map(|c| c.x), [3. / 16.; 4]);
        assert!(west.uvs.iter().all(|&uv| uv == Vec2::new(3.5, 4.5) / 16.));
        let top: Vec<_> =
            m.faces.iter().filter(|f| f.normal == Vec3::Y).collect();
        assert_eq!(top.len(), 2);
        // Image row 4 spans model heights 11/16..12/16; its top edge lies at 12/16.
        for face in top {
            assert_eq!(face.corners.map(|c| c.y), [12. / 16.; 4]);
        }
    }

    /// Display files use degrees and 1/16-block translations.
    #[test]
    fn display_transform_converts_minecraft_units() {
        let file: TransformFile = serde_json::from_str(
            r#"{"rotation":[90,0,0],"translation":[8,0,0],"scale":[2,2,2]}"#,
        )
        .unwrap();
        let t = DisplayTransform::from(&file);
        assert_eq!(
            (t.translation, t.scale),
            (Vec3::new(0.5, 0., 0.), Vec3::splat(2.))
        );
        assert!(
            t.rotation
                .abs_diff_eq(Quat::from_rotation_x(FRAC_PI_2), 1e-6)
        );
    }

    /// The left hand's pose mirrors the right's across the body: X offsets flip and turns
    /// about Y and Z reverse; mirroring twice gives the pose back.
    #[test]
    fn mirrored_flips_across_the_body() {
        let right = DisplayTransform {
            translation: Vec3::new(1., 2., 3.),
            rotation: Quat::from_rotation_y(0.5),
            scale: Vec3::splat(0.4),
        };
        let left = right.mirrored();
        assert_eq!(left.translation, Vec3::new(-1., 2., 3.));
        assert!(
            left.rotation.angle_between(Quat::from_rotation_y(-0.5)) < 1e-6
        );
        assert_eq!(left.scale, right.scale);
        assert_eq!(left.mirrored(), right);
    }

    /// Explicit `*_lefthand` poses override mirroring and survive `DisplayFile::or` inheritance,
    /// while omitted ones fall back to mirroring the right hand.
    #[test]
    fn explicit_left_hand_poses_override_mirroring() {
        let parent: DisplayFile = serde_json::from_str(
            r#"{
                "thirdperson_righthand": {"rotation": [-4.5, -90, 0], "translation": [0, 1, 2]},
                "thirdperson_lefthand": {"rotation": [-4.5, -90, 0], "translation": [0, 1, 2]},
                "firstperson_righthand": {"rotation": [-60, -10, 20], "translation": [1, 2, 3]}
            }"#,
        )
        .unwrap();
        let child: DisplayFile = serde_json::from_str(
            r#"{
                "firstperson_lefthand": {"rotation": [120, -10, -160], "translation": [-1, 2, 3]}
            }"#,
        )
        .unwrap();
        let parent_display = ItemDisplay::from(parent);
        // Explicit thirdperson_lefthand keeps its exact rotation instead of mirroring Y to +90.
        assert_eq!(
            parent_display
                .hand_pose(DisplayView::ThirdPerson, DisplayHand::Left),
            parent_display
                .hand_pose(DisplayView::ThirdPerson, DisplayHand::Right)
        );
        // Omitted firstperson_lefthand falls back to mirroring firstperson_righthand.
        assert_eq!(
            parent_display
                .hand_pose(DisplayView::FirstPerson, DisplayHand::Left),
            parent_display
                .hand_pose(DisplayView::FirstPerson, DisplayHand::Right)
                .mirrored()
        );
        // Child overrides firstperson_lefthand while inheriting thirdperson_lefthand from parent.
        let merged = ItemDisplay::from(child.or(parent));
        assert_eq!(
            merged.hand_pose(DisplayView::ThirdPerson, DisplayHand::Left),
            parent_display
                .hand_pose(DisplayView::ThirdPerson, DisplayHand::Left)
        );
        assert_eq!(
            merged.hand_pose(DisplayView::FirstPerson, DisplayHand::Left),
            DisplayTransform::from(
                child.firstperson_lefthand.as_ref().unwrap()
            )
        );
    }
}
