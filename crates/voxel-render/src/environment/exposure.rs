//! Exposure that adapts to the light around the eye, as Iris shader packs do with
//! `eyeBrightnessSmooth`: entering a dark cave slowly brightens the view, stepping back into
//! daylight quickly recovers from the glare.

use bevy::camera::Exposure;
use bevy::math::StableInterpolate;
use bevy::prelude::*;

use crate::{CameraEnvironment, ShaderOptions};

/// How far a camera's exposure has adapted to the light around its eye, as an EV offset that
/// brightens the view.
#[derive(Component, Clone, Copy, Debug, Default)]
pub struct EyeAdaptation {
    /// The offset reached so far; `None` until the first frame, which adopts its target at
    /// once so a new camera never fades in.
    offset: Option<f32>,
}

impl EyeAdaptation {
    /// Exposure at full daylight, which the scene's light was tuned for. The voxel shaders
    /// fold the same EV into `INVERSE_EV13_EXPOSURE` in `cell_light.wesl`.
    pub const BASE_EV: f32 = 13.0;
    /// EV the view brightens by in a pitch-dark cell.
    pub const ADAPT: f32 = 2.5;
    /// Time constant, in seconds, of adapting to darker surroundings.
    pub const DARK_ADAPTATION: f32 = 3.0;
    /// Time constant, in seconds, of adapting to brighter surroundings.
    pub const LIGHT_ADAPTATION: f32 = 0.8;

    /// The offset the eye adapts toward in `eye_light` (sky, block light, 0 to 1). Squaring
    /// the darkness leaves half-lit shade nearly alone and saves the full lift for caves.
    #[must_use]
    pub(crate) fn target_offset(eye_light: Vec2) -> f32 {
        let darkness = 1.0 - eye_light.max_element().clamp(0.0, 1.0);
        Self::ADAPT * darkness * darkness
    }

    /// Moves the offset toward `target` over `dt` seconds and returns it: exponentially, with
    /// the slow dark time constant while the offset grows and the quick light one while it
    /// shrinks.
    pub(crate) fn step(&mut self, target: f32, dt: f32) -> f32 {
        let offset = match self.offset {
            None => target,
            Some(mut current) => {
                let tau = if target > current {
                    Self::DARK_ADAPTATION
                } else {
                    Self::LIGHT_ADAPTATION
                };
                current.smooth_nudge(&target, 1.0 / tau, dt);
                current
            }
        };
        self.offset = Some(offset);
        offset
    }

    /// Sets each world camera's EV from its adapted offset and the exposure compensation. Only
    /// the offset is smoothed: compensation applies at once, and turning adaptation off drops
    /// the offset immediately.
    pub(crate) fn adapt(
        time: Res<'_, Time>,
        options: Res<'_, ShaderOptions>,
        mut cameras: Query<
            '_,
            '_,
            (&CameraEnvironment, &mut Self, &mut Exposure),
        >,
    ) {
        let post = &options.post;
        for (environment, mut eye, mut exposure) in &mut cameras {
            let offset = if post.eye_adaptation {
                let target = Self::target_offset(environment.eye_light);
                eye.step(target, time.delta_secs())
            } else {
                // A later switch back on adopts its target at once instead of easing in.
                eye.offset = None;
                0.0
            };
            let ev100 = Self::BASE_EV + post.exposure_compensation - offset;
            if (exposure.ev100 - ev100).abs() > 1e-4 {
                exposure.ev100 = ev100;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::ShaderProfile;

    /// The offset grows with darkness, squared.
    #[test]
    fn target_offset_follows_the_eye_light() {
        for (light, offset) in [
            (Vec2::new(1., 0.), 0.0),
            (Vec2::new(0., 0.), 2.5),
            (Vec2::new(0., 1.), 0.0),
            (Vec2::new(0.5, 0.), 0.625),
        ] {
            let target = EyeAdaptation::target_offset(light);
            assert!((target - offset).abs() < 1e-6, "{light}: {target}");
        }
    }

    /// Eyes adapt to the dark over about three seconds and to the light in under one.
    #[test]
    fn offset_adapts_slowly_to_dark_and_quickly_to_light() {
        let dt = 1. / 60.;
        let mut eye = EyeAdaptation::default();
        // The first step takes the target at once, so a fresh camera never fades in.
        assert!(eye.step(0., dt).abs() < 1e-6);
        let mut last = 0.;
        for _ in 0..180 {
            let offset = eye.step(2.5, dt);
            assert!(offset >= last, "darkening went back: {offset} < {last}");
            last = offset;
        }
        assert!(2.5 - last <= 2.5 / std::f32::consts::E + 1e-3, "{last}");
        assert!(2.5 - last > 0.5, "adapted to the dark too fast: {last}");
        let start = last;
        for _ in 0..48 {
            let offset = eye.step(0., dt);
            assert!(offset <= last, "brightening went back: {offset} > {last}");
            last = offset;
        }
        assert!(last <= start / std::f32::consts::E + 1e-3, "{last}");
    }

    /// An app that adapts the exposure of one camera standing in `light`.
    fn adapting_app(light: Vec2) -> (App, Entity) {
        let mut app = App::new();
        app.insert_resource(ShaderProfile::High.options())
            .insert_resource(Time::<()>::default())
            .add_systems(Update, EyeAdaptation::adapt);
        let camera = app
            .world_mut()
            .spawn((
                CameraEnvironment {
                    eye_light: light,
                    ..default()
                },
                Exposure {
                    ev100: EyeAdaptation::BASE_EV,
                },
            ))
            .id();
        (app, camera)
    }

    /// Runs one frame `seconds` long and returns the camera's EV.
    fn frame(app: &mut App, camera: Entity, seconds: f32) -> f32 {
        app.world_mut()
            .resource_mut::<Time>()
            .advance_by(Duration::from_secs_f32(seconds));
        app.update();
        app.world().get::<Exposure>(camera).expect("camera").ev100
    }

    /// Compensation applies within a frame, and turning adaptation off drops the offset at once.
    #[test]
    fn compensation_is_immediate_and_disabling_snaps() {
        let (mut app, camera) = adapting_app(Vec2::ZERO);
        // A fresh camera starts fully adapted to its dark cell.
        assert!((frame(&mut app, camera, 0.016) - 10.5).abs() < 1e-4);
        app.world_mut()
            .resource_mut::<ShaderOptions>()
            .post
            .exposure_compensation = 1.0;
        assert!((frame(&mut app, camera, 0.016) - 11.5).abs() < 1e-4);
        app.world_mut()
            .resource_mut::<ShaderOptions>()
            .post
            .eye_adaptation = false;
        assert!((frame(&mut app, camera, 0.016) - 14.0).abs() < 1e-4);
    }
}
