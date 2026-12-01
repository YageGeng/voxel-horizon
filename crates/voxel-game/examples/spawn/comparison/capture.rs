//! Compares repeated window readbacks outside the timed interval.
use bevy::{
    prelude::*,
    render::view::screenshot::{Screenshot, ScreenshotCaptured},
};
use std::time::Duration;

/// Two images per mode distinguish reproducible differences from temporal variation.
#[derive(Default, Resource)]
pub(super) struct Capture {
    previous: Vec<Vec<u8>>,
    pub(super) compared: usize,
}

impl Capture {
    /// Freezes animated textures on the capture frame and records the asynchronous result.
    pub(super) fn request(
        commands: &mut Commands<'_, '_>,
        clock: &mut Time,
        name: &'static str,
        round: usize,
    ) {
        *clock = Time::default();
        clock.advance_by(Duration::from_secs(1));
        commands.spawn(Screenshot::primary_window()).observe(
            move |event: On<'_, '_, ScreenshotCaptured>,
                  mut state: ResMut<'_, Self>,
                  mut exit: MessageWriter<'_, AppExit>| {
                if let Err(reason) = state.record(&event.image, name, round) {
                    tracing::error!(
                        "Window comparison failed for {name}: {reason}"
                    );
                    exit.write(AppExit::error());
                }
            },
        );
    }

    /// Counts reproducible differences larger than one display level across both ABBA repetitions.
    fn record(
        &mut self,
        image: &Image,
        name: &str,
        round: usize,
    ) -> Result<(), &'static str> {
        let pixels = image.data.as_deref().ok_or("no pixel data")?;
        if self.previous.len() != round
            || !pixels.len().is_multiple_of(4)
            || self
                .previous
                .first()
                .is_some_and(|r| r.len() != pixels.len())
        {
            return Err("capture order or window size changed");
        }
        if round < 3 {
            self.previous.push(pixels.to_vec());
            return Ok(());
        }
        let [a, b, c] = self.previous.as_slice() else {
            return Err("incomplete reference images");
        };
        let mut stable = 0;
        let mut baseline_noise = 0;
        for (((a, b), c), d) in a
            .as_chunks::<4>()
            .0
            .iter()
            .zip(b.as_chunks::<4>().0.iter())
            .zip(c.as_chunks::<4>().0.iter())
            .zip(pixels.as_chunks::<4>().0.iter())
        {
            let channels = a.iter().zip(b).zip(c).zip(d).take(3);
            // [a,d] is the observed baseline range; [b,c] is the culled range.
            stable +=
                usize::from(channels.clone().any(|(((&a, &b), &c), &d)| {
                    a.min(d).saturating_sub(b.max(c)) > 1
                        || b.min(c).saturating_sub(a.max(d)) > 1
                }));
            baseline_noise += usize::from(
                channels
                    .into_iter()
                    .any(|(((&a, _), _), &d)| a.abs_diff(d) > 1),
            );
        }
        println!(
            "{name} window comparison: {stable} / {} repeatably different pixels, {baseline_noise} differing between baseline captures",
            pixels.len() / 4
        );
        self.previous.clear();
        if stable != 0 {
            return Err("culling reproducibly changed the window image");
        }
        self.compared += 1;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Identical reference captures must reject a reproducibly missing terrain pixel.
    #[test]
    fn repeatable_difference_fails_and_temporal_variation_passes() {
        for (values, pass) in
            [([90, 0, 0, 90], false), ([89, 90, 91, 92], true)]
        {
            let mut app = App::new();
            app.init_resource::<Capture>();
            let mut clock = Time::default();
            for (round, rgb) in values.into_iter().enumerate() {
                let world = app.world_mut();
                Capture::request(
                    &mut world.commands(),
                    &mut clock,
                    "test",
                    round,
                );
                world.flush();
                let entity = world
                    .query_filtered::<Entity, With<Screenshot>>()
                    .single(world)
                    .unwrap();
                let image = Image {
                    data: Some(vec![rgb, 0, 0, 255]),
                    ..default()
                };
                world.trigger(ScreenshotCaptured { entity, image });
                world.despawn(entity);
                assert_eq!(
                    app.should_exit(),
                    (round == 3 && !pass).then(AppExit::error)
                );
            }
            assert_eq!(
                app.world().resource::<Capture>().compared,
                usize::from(pass)
            );
        }
    }
}
