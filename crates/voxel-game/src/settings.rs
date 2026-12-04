//! The player's saved preferences: loaded at launch, applied to the window, frame pacing and
//! render quality, and written back after changes.

use std::time::{Duration, Instant};

use bevy::prelude::*;
use bevy::render::renderer::RenderAdapterInfo;
use bevy::settings::{SaveSettingsDeferred, SaveSettingsSync, SettingsPlugin};
use bevy::window::{PresentMode, PrimaryWindow};
use voxel_player::GameSettings;
use voxel_render::TerrainQuality;
use voxel_world::StreamingConfig;

/// Loads [`GameSettings`] from `voxel-horizon/settings.toml` in the user's config directory
/// (`~/.config` on Linux) and keeps the window, frame cap, render quality and terrain streaming
/// radius in step with them.
///
/// Only the game executable adds this, so examples and tests never touch the player's file.
pub struct SavedSettings;

impl Plugin for SavedSettings {
    fn build(&self, app: &mut App) {
        // Loading happens while the plugin builds, after the player plugin registered the type.
        app.add_plugins(SettingsPlugin::new(Self::APP_NAME));
        app.world_mut().resource_mut::<GameSettings>().repair();
        app.add_systems(
            Update,
            (
                Self::apply_vsync,
                Self::apply_quality,
                Self::apply_render_distance,
                Self::save_later,
            )
                .run_if(resource_changed::<GameSettings>),
        )
        .add_systems(Last, (Self::save_on_exit, FrameLimiter::wait).chain());
    }
}

impl SavedSettings {
    /// Directory name of the settings file.
    const APP_NAME: &str = "voxel-horizon";

    /// Presents with or without waiting for the display refresh, as chosen.
    fn apply_vsync(
        settings: Res<'_, GameSettings>,
        mut windows: Query<'_, '_, &mut Window, With<PrimaryWindow>>,
    ) {
        let mode = if settings.vsync {
            PresentMode::AutoVsync
        } else {
            PresentMode::AutoNoVsync
        };
        for mut window in &mut windows {
            if window.present_mode != mode {
                tracing::info!("window present mode {:?}", mode);
                window.present_mode = mode;
            }
        }
    }

    /// Resolves the chosen graphics tier, letting the GPU type decide in automatic mode.
    fn apply_quality(
        settings: Res<'_, GameSettings>,
        adapter: Res<'_, RenderAdapterInfo>,
        mut quality: ResMut<'_, TerrainQuality>,
    ) {
        quality.set_if_neq(
            settings
                .graphics
                .tier()
                .unwrap_or_else(|| adapter.device_type.into()),
        );
    }

    /// Streams terrain out to the chosen distance; other preference changes leave the
    /// streaming plan alone.
    fn apply_render_distance(
        settings: Res<'_, GameSettings>,
        mut streaming: ResMut<'_, StreamingConfig>,
    ) {
        if streaming.radius != settings.render_distance {
            tracing::info!(
                "render distance {} -> {} chunks",
                streaming.radius,
                settings.render_distance
            );
            streaming.radius = settings.render_distance;
        }
    }

    /// Writes changes a second after the last one, so a dragged slider saves once.
    fn save_later(mut commands: Commands<'_, '_>) {
        commands.queue(SaveSettingsDeferred::default());
    }

    /// Writes pending changes before the app exits.
    fn save_on_exit(
        mut exits: MessageReader<'_, '_, AppExit>,
        mut commands: Commands<'_, '_>,
    ) {
        if exits.read().next().is_some() {
            tracing::info!("saving settings before exit");
            commands.queue(SaveSettingsSync::IfChanged);
        }
    }
}

/// End of the previous frame, so the next one can wait out the frame cap.
#[derive(Default)]
struct FrameLimiter {
    last: Option<Instant>,
}

impl FrameLimiter {
    /// Time left at `now` before the next frame may start under `budget`.
    fn remaining(&self, budget: Option<Duration>, now: Instant) -> Duration {
        match (budget, self.last) {
            (Some(budget), Some(last)) => {
                (last + budget).saturating_duration_since(now)
            }
            _ => Duration::ZERO,
        }
    }

    /// Sleeps until the cap allows the next frame, spinning the last millisecond because
    /// sleeps overshoot.
    fn wait(mut limiter: Local<'_, Self>, settings: Res<'_, GameSettings>) {
        let now = Instant::now();
        let wait = limiter.remaining(settings.frame_budget(), now);
        if !wait.is_zero() {
            let deadline = now + wait;
            std::thread::sleep(wait.saturating_sub(Duration::from_millis(1)));
            while Instant::now() < deadline {
                std::hint::spin_loop();
            }
        }
        limiter.last = Some(Instant::now());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// No cap and late frames never wait; an early frame waits for the rest of its budget.
    #[test]
    fn frame_limiter_waits_only_for_the_unspent_budget() {
        let start = Instant::now();
        let limiter = FrameLimiter { last: Some(start) };
        let budget = Some(Duration::from_millis(16));
        assert_eq!(limiter.remaining(None, start), Duration::ZERO);
        assert_eq!(
            limiter.remaining(budget, start + Duration::from_millis(16)),
            Duration::ZERO
        );
        assert_eq!(
            limiter.remaining(budget, start + Duration::from_millis(40)),
            Duration::ZERO
        );
        assert_eq!(
            limiter.remaining(budget, start + Duration::from_millis(6)),
            Duration::from_millis(10)
        );
        assert_eq!(
            FrameLimiter::default().remaining(budget, start),
            Duration::ZERO
        );
    }
}
