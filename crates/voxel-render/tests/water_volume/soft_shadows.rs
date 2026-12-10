//! Soft shadows: Bevy's percentage-closer soft shadows widen the penumbra as the sun's soft
//! shadow size grows, while the internal sun lookups stay hard.

use bevy::light::ShadowFilteringMethod;

use super::ambient::quadrant;
use super::optics::EXTENT;
use super::*;

/// Frames averaged per measurement: soft shadows sample a noise pattern that turns each
/// frame, which the temporal filter would average away.
const FRAMES: usize = 8;

impl Scene {
    /// The top-down sunlit ground with its left half in the shadow of a plate 10 blocks up,
    /// filtered temporally as under TAA.
    fn penumbra() -> Self {
        let mut scene = Self::ambient(ambient::SUN);
        scene.shade_left();
        let ground: Vec<_> = [
            ambient::SHADE_TOP,
            ambient::SHADE_BOTTOM,
            ambient::SUN_TOP,
            ambient::SUN_BOTTOM,
        ]
        .into_iter()
        .map(|point| quadrant(point, 15, 0, false))
        .collect();
        scene.spawn_ground(&ground);
        let cameras: Vec<_> = scene.views.iter().map(|(_, c, _)| *c).collect();
        for camera in cameras {
            scene
                .app
                .world_mut()
                .entity_mut(camera)
                .insert(ShadowFilteringMethod::Temporal);
        }
        // The game's cascades, whose depth ranges scale Bevy's penumbra.
        let cascades = bevy::light::CascadeShadowConfigBuilder {
            num_cascades: 4,
            maximum_distance: 160.,
            ..default()
        }
        .build();
        let world = scene.app.world_mut();
        for mut config in world
            .query::<&mut bevy::light::CascadeShadowConfig>()
            .iter_mut(world)
        {
            *config = cascades.clone();
        }
        // A first frame sizes the viewport, which projecting the measured row needs.
        scene.frames("settle");
        scene
    }

    /// Pixels between 10% and 90% of the way from shadow to sunlight across the shadow's
    /// edge, in every view, averaged over [`FRAMES`] frames with soft shadow `size`.
    fn penumbra_width(&mut self, size: Option<f32>) -> Vec<(String, f32)> {
        self.sun(|sun| sun.soft_shadow_size = size);
        // Columns from deep shade to full sun along a row clear of the quadrant seams.
        let left = self.screen(Vec3::new(-2.2, 0., 0.6));
        let right = self.screen(Vec3::new(2.2, 0., 0.6));
        let mut sums: Vec<(String, Vec<f32>)> = Vec::new();
        for frame in 0..FRAMES {
            for (i, (view, pixels)) in self
                .frames(&format!("soft shadow {size:?} frame {frame}"))
                .into_iter()
                .enumerate()
            {
                let row: Vec<f32> = (left.x..right.x)
                    .map(|x| {
                        let color = pixels
                            .get((left.y * EXTENT + x) as usize)
                            .expect("pixel inside the frame");
                        color.element_sum() / 3.
                    })
                    .collect();
                match sums.get_mut(i) {
                    Some((_, sum)) => {
                        sum.iter_mut().zip(row).for_each(|(s, v)| *s += v)
                    },
                    None => sums.push((view, row)),
                }
            }
        }
        sums.into_iter()
            .map(|(view, sum)| {
                let shade = sum.first().copied().unwrap_or_default();
                let sun = sum.last().copied().unwrap_or_default();
                let crossing = |share: f32| {
                    let level = shade + (sun - shade) * share;
                    sum.iter().position(|v| *v >= level).unwrap_or(sum.len())
                        as f32
                };
                (view, crossing(0.9) - crossing(0.1))
            })
            .collect()
    }
}

/// A larger soft shadow size widens the penumbra; without soft shadows it is narrowest.
#[test]
#[ignore = "requires a graphics adapter; run with --ignored"]
fn larger_lights_widen_the_penumbra() {
    let mut scene = Scene::penumbra();
    let hard = scene.penumbra_width(None);
    let small = scene.penumbra_width(voxel_render::SoftShadows::Small.size());
    let large = scene.penumbra_width(voxel_render::SoftShadows::Large.size());
    for (((view, hard), (_, small)), (_, large)) in
        hard.iter().zip(&small).zip(&large)
    {
        // About 53 pixels per block: the small light widens the edge by a few pixels, the
        // large one by about half a block.
        assert!(*small > hard + 2., "{view}: small {small}, hard {hard}");
        assert!(*large > small + 10., "{view}: large {large}, small {small}");
    }
}
