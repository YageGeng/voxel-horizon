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

/// Width in pixels of the centred band that straddles the moving shadow edge.
const BAND: usize = 128;
/// Columns at each side of the band that stay fully shaded or fully lit.
const REFERENCE: usize = BAND / 8;
/// Rows trimmed from the top and bottom of the view, away from vignetting.
const MARGIN: u32 = 32;
/// Simulated frame rate; the authoritative clock still advances once per second.
const RATE: usize = 120;
/// Two seconds of consecutive frames.
const TRACE: usize = 2 * RATE;

/// Integrate the shadow fraction across a band of ground. A threshold on
/// one row would round the position to a pixel and hide subpixel motion.
fn shadow_edge(image: &Image) -> f32 {
    let left = EXTENT / 2 - BAND as u32 / 2;
    let mut columns = [0.; BAND];
    for (x, sum) in columns.iter_mut().enumerate() {
        for y in MARGIN..EXTENT - MARGIN {
            *sum += image
                .get_color_at(left + x as u32, y)
                .expect("ground pixel")
                .to_linear()
                .green;
        }
    }
    // The outer strips stay fully shaded and fully lit throughout the run.
    let dark = columns[..REFERENCE].iter().sum::<f32>() / REFERENCE as f32;
    let bright =
        columns[BAND - REFERENCE..].iter().sum::<f32>() / REFERENCE as f32;
    assert!(bright - dark > 10., "missing shadow: {dark}..{bright}");
    columns.iter().map(|v| (bright - v) / (bright - dark)).sum()
}

impl Scene {
    /// Capture every consecutive frame at `RATE` Hz, even when GPU readbacks
    /// arrive out of order. Only the authoritative clock advances in packets.
    fn shadow_motion(&mut self) -> [f32; TRACE] {
        use bevy::time::TimeUpdateStrategy;
        use voxel_core::DayTime;

        self.readback("shadow motion", |_, _| {});
        let (_, _, target) = self.views.first().expect("dry view");
        // Settle TAA with the optics fixture's frozen clock before starting.
        for _ in 0..32 {
            self.app.update();
        }
        let mut edges = [0.; TRACE];
        let (send, received) = mpsc::channel();
        self.app.insert_resource(TimeUpdateStrategy::ManualDuration(
            Duration::from_secs_f64(1. / RATE as f64),
        ));
        for frame in 0..edges.len() {
            if (frame + 1) % RATE == 0 {
                self.app.world_mut().resource_mut::<DayTime>().ticks +=
                    u64::from(DayTime::TPS);
            }
            let send = send.clone();
            self.app
                .world_mut()
                .spawn(Screenshot::image(target.clone()))
                .observe(move |shot: On<'_, '_, ScreenshotCaptured>| {
                    send.send((frame, shadow_edge(&shot.image)))
                        .expect("receiver outlives every readback");
                });
            self.app.update();
        }
        let deadline = Instant::now() + Duration::from_secs(30);
        let mut remaining = edges.len();
        while remaining > 0 {
            assert!(Instant::now() < deadline, "{remaining} frames missing");
            self.app.update();
            for (frame, edge) in received.try_iter() {
                *edges.get_mut(frame).expect("requested frame") = edge;
                remaining -= 1;
            }
        }
        edges
    }
}

/// The plate's shadow must slide along the ground between packets without
/// the entire edge jumping together when it crosses a shadow-map column.
#[test]
#[ignore = "requires a graphics adapter; run with --ignored"]
fn moving_sun_advances_the_shadow_edge_smoothly() {
    use voxel_core::DayTime;
    use voxel_render::ShaderProfile;

    let mut scene = Scene::optics();
    // High enables TAA on both fixture views. One is enough for this trace.
    let (_, other, _) = scene.views.pop().expect("second optics view");
    scene.app.world_mut().despawn(other);
    scene.place_views(
        Transform::from_xyz(0., 1.6, 0.).looking_to(Vec3::NEG_Y, Vec3::NEG_Z),
    );
    scene.shade_left();
    scene.spawn_ground(&[(
        Vec2::splat(-4.),
        Vec2::splat(4.),
        0.,
        PackedVertex::builder().layer(GREY).light(light(0)).build(),
    )]);
    // Retain PCSS and TAA, isolating the edge from upscaling and post effects.
    let mut options = ShaderProfile::High.options();
    options.post.render_scale = 1.;
    options.post.bloom = 0.;
    options.post.sharpening = 0.;
    scene
        .app
        .insert_resource(options)
        .insert_resource(State::new(GameState::InGame))
        .insert_resource(DayTime {
            ticks: DayTime::DAY / 2,
            advance: true,
        });

    let edges = scene.shadow_motion();
    // A ten-block caster moves about 0.07 blocks in two seconds at noon,
    // or 13.5 pixels at this eye height. Allow TAA lag and sampling noise.
    let travel = edges[edges.len() - 1] - edges[0];
    let peak = edges
        .windows(2)
        .map(|w| (w[1] - w[0]).abs())
        .fold(0., f32::max);
    assert!((10.0..17.0).contains(&travel), "travel {travel} px");
    assert!(peak < 0.35, "jump of {peak} px over {travel} px");
}
