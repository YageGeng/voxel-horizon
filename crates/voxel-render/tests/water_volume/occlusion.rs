//! Screen-space ambient occlusion: corners darken, open ground, the sky and the hand do not,
//! fog hides it, and turning it off restores the frame exactly.

use voxel_render::{HeightLayer, Occlusion, ScreenSpaceOcclusion, TerrainFog};

use super::ambient::quadrant;
use super::optics::{Frames, horizontal};
use super::*;

/// Ground beside a one-block step at x = 0, where the floor meets the step's wall.
const CORNER: Vec3 = Vec3::new(-0.1, 0., 0.6);
/// Open ground two blocks from the step.
const OPEN: Vec3 = Vec3::new(-2., 0., 0.6);

impl Scene {
    /// The sunlit top-down ground at y = 0 for x < 0, and the top of a one-block step for
    /// x > 0.
    fn step() -> Self {
        let mut scene = Self::ambient(ambient::SUN);
        let floor = [ambient::SHADE_TOP, ambient::SHADE_BOTTOM]
            .map(|point| quadrant(point, 15, 0, false));
        let top = [ambient::SUN_TOP, ambient::SUN_BOTTOM].map(|point| {
            let (min, max, _, vertex) = quadrant(point, 15, 0, false);
            (min, max, 1., vertex)
        });
        scene.spawn_ground(&[floor, top].concat());
        scene
    }

    /// Gives every view occlusion of `quality`, or takes it away.
    fn occlude(&mut self, quality: Occlusion) {
        let cameras: Vec<_> = self.views.iter().map(|(_, c, _)| *c).collect();
        for camera in cameras {
            let mut entity = self.app.world_mut().entity_mut(camera);
            match ScreenSpaceOcclusion::of(quality) {
                Some(occlusion) => entity.insert(occlusion),
                None => entity.remove::<ScreenSpaceOcclusion>(),
            };
        }
    }
}

/// Largest channel difference between two sets of frames, per view.
fn worst(a: &Frames, b: &Frames) -> Vec<(String, f32)> {
    a.iter()
        .zip(b)
        .map(|((view, a), (_, b))| {
            let diff = a
                .iter()
                .zip(b)
                .map(|(x, y)| (*x - *y).abs().max_element())
                .fold(0., f32::max);
            (view.clone(), diff)
        })
        .collect()
}

/// The floor beside a step darkens at both qualities, in single-sampled and multisampled
/// views, while open ground keeps its light.
#[test]
#[ignore = "requires a graphics adapter; run with --ignored"]
fn corners_darken_and_open_ground_does_not() {
    let mut scene = Scene::step();
    let off = scene.ground("no occlusion", &[CORNER, OPEN]);
    for quality in [Occlusion::Low, Occlusion::High] {
        scene.occlude(quality);
        let on =
            scene.ground(&format!("{quality:?} occlusion"), &[CORNER, OPEN]);
        for ((view, on), (_, off)) in on.iter().zip(&off) {
            assert!(
                on[0].element_sum() < off[0].element_sum() - 0.03,
                "{view} {quality:?}: corner {} with occlusion, {} without",
                on[0],
                off[0]
            );
            assert!(
                on[1].abs_diff_eq(off[1], 0.005),
                "{view} {quality:?}: open ground {} with occlusion, {} without",
                on[1],
                off[1]
            );
        }
    }
}

/// The sky and a face closer than the player's half width, which only the hand can be, stay
/// exactly as without occlusion.
#[test]
#[ignore = "requires a graphics adapter; run with --ignored"]
fn sky_and_near_pixels_stay() {
    let mut scene = Scene::ambient(ambient::SUN);
    // A face 0.2 blocks under the eye over part of the view; the rest is sky.
    let near = quadrant(ambient::SUN_TOP, 15, 0, false);
    scene.spawn_voxels(
        horizontal(
            &[(near.0 * 0.05, near.1 * 0.05, 5.8, near.3)],
            super::optics::ABOVE,
        ),
        false,
    );
    let off = scene.frames("no occlusion");
    scene.occlude(Occlusion::High);
    let on = scene.frames("occlusion");
    for (view, diff) in worst(&on, &off) {
        assert!(diff < 1e-3, "{view}: pixels differ by up to {diff}");
    }
}

/// Where fog hides the scene, it hides the occlusion too.
#[test]
#[ignore = "requires a graphics adapter; run with --ignored"]
fn fog_hides_occlusion() {
    let mut scene = Scene::step();
    // A border fog that has fully faded everything: the top-down eye sees the corner only
    // 0.6 blocks away horizontally, and the fade spans at least a block.
    scene.write_fog(
        TerrainFog::builder()
            .border(voxel_render::BorderFog {
                start: -1.,
                end: 0.,
            })
            .haze(HeightLayer::NONE)
            .build(),
    );
    let off = scene.ground("no occlusion", &[CORNER]);
    scene.occlude(Occlusion::High);
    let on = scene.ground("occlusion", &[CORNER]);
    for ((view, on), (_, off)) in on.iter().zip(&off) {
        assert!(
            on[0].abs_diff_eq(off[0], 0.005),
            "{view}: corner {} with occlusion, {} without",
            on[0],
            off[0]
        );
    }
}

/// Taking occlusion away restores exactly the frame of a view that never had it.
#[test]
#[ignore = "requires a graphics adapter; run with --ignored"]
fn off_matches_baseline() {
    let mut scene = Scene::step();
    let baseline = scene.frames("never occluded");
    scene.occlude(Occlusion::High);
    scene.frames("occluded");
    scene.occlude(Occlusion::Off);
    let off = scene.frames("occlusion removed");
    for (view, diff) in worst(&off, &baseline) {
        assert!(diff < 1e-3, "{view}: pixels differ by up to {diff}");
    }
}
