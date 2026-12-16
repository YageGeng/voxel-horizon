//! Local preferences applied to the window, audio, frame pacing, shaders and streaming.

use std::time::{Duration, Instant};

use bevy::prelude::*;
use bevy::settings::{SaveSettingsDeferred, SaveSettingsSync, SettingsPlugin};
use bevy::window::{PresentMode, PrimaryWindow};
use voxel_audio::{MixVoices, SoundMix};
use voxel_render::{AutoProfile, ShaderOptions};
use voxel_ui::GameSettings;
use voxel_world::StreamingConfig;

/// Loads [`GameSettings`] from `voxel-horizon/settings.toml` in the user's config directory
/// (`~/.config` on Linux) and keeps the window, frame cap, shader options and terrain streaming
/// radius in step with them.
///
/// Only the game executable adds this, so examples and tests never touch the player's file.
pub struct SavedSettings;

impl Plugin for SavedSettings {
    /// Load local preferences once and apply changes before the corresponding consumers.
    fn build(&self, app: &mut App) {
        // Loading happens while the plugin builds, after the player plugin registered the type.
        app.add_plugins(SettingsPlugin::new(Self::APP_NAME));
        app.world_mut().resource_mut::<GameSettings>().repair();
        app.add_systems(
            Update,
            (
                Self::apply_vsync,
                Self::apply_shaders,
                Self::apply_render_distance,
                Self::save_later,
            )
                .run_if(resource_changed::<GameSettings>),
        )
        // Only the production preferences plugin owns the mix. Examples keep manual faders.
        .add_systems(
            PostUpdate,
            Self::apply_audio
                .before(MixVoices)
                .run_if(resource_changed::<GameSettings>),
        )
        .add_systems(Last, (Self::save_on_exit, FrameLimiter::wait).chain());
    }
}

impl SavedSettings {
    /// Directory name of the settings file.
    const APP_NAME: &str = "voxel-horizon";

    /// Gate the master without rewriting saved faders or restarting active loops.
    /// Standalone clients can apply in-memory preferences without enabling file persistence.
    pub fn apply_audio(
        settings: Res<'_, GameSettings>,
        mix: Option<ResMut<'_, SoundMix>>,
    ) {
        if let Some(mut mix) = mix {
            let audio = settings.audio;
            mix.set_if_neq(
                SoundMix::builder()
                    .master(if audio.muted { 0. } else { audio.master })
                    .ambient(audio.ambient)
                    .effects(audio.effects)
                    .music(audio.music)
                    .build(),
            );
        }
    }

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

    /// Renders with the chosen shader preset or custom options, letting the adapter decide
    /// what automatic means, or with the classic options while shaders are off. A fixed
    /// preset also stores its options, so the saved file shows real values to anyone who
    /// edits it; switching shaders off never overwrites them.
    fn apply_shaders(
        mut settings: ResMut<'_, GameSettings>,
        auto: Res<'_, AutoProfile>,
        mut options: ResMut<'_, ShaderOptions>,
    ) {
        let effective = settings.shaders.effective(auto.0);
        // Custom options are their own effective value, so only fixed presets write back.
        if settings.shaders.options != effective {
            settings.shaders.options = effective;
        }
        options.set_if_neq(settings.shaders.rendered(auto.0));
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
            },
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
    use bevy::ecs::system::RunSystemOnce;
    use voxel_render::ShaderProfile;

    /// A preset that is not custom writes the options it renders with back into the
    /// settings, so the saved file shows what actually renders.
    #[test]
    fn fixed_presets_store_their_effective_options() {
        let mut world = World::new();
        world.insert_resource(GameSettings::default());
        world.insert_resource(AutoProfile(ShaderProfile::Low));
        world.insert_resource(ShaderProfile::High.options());
        world.run_system_once(SavedSettings::apply_shaders).unwrap();
        let low = ShaderProfile::Low.options();
        assert_eq!(world.resource::<ShaderOptions>(), &low);
        assert_eq!(world.resource::<GameSettings>().shaders.options, low);
    }

    /// With shaders off, the classic options render while the saved options stay the preset's.
    #[test]
    fn classic_mode_keeps_saved_options() {
        let mut world = World::new();
        let mut settings = GameSettings::default();
        settings.shaders.enabled = false;
        world.insert_resource(settings);
        world.insert_resource(AutoProfile(ShaderProfile::Low));
        world.insert_resource(ShaderProfile::High.options());
        world.run_system_once(SavedSettings::apply_shaders).unwrap();
        assert_eq!(
            world.resource::<ShaderOptions>(),
            &ShaderOptions::classic()
        );
        assert_eq!(
            world.resource::<GameSettings>().shaders.options,
            ShaderProfile::Low.options()
        );
    }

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
