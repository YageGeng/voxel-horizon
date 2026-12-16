//! Loading a hand-edited `settings.toml`.
//!
//! The settings plugin reads the file from the user's config directory, which only the
//! environment chooses. The parent test therefore re-runs this binary with a private
//! `XDG_CONFIG_HOME`, so no test ever reads or writes the player's real settings.

use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, Instant};

use bevy::prelude::*;
use bevy::time::TimeUpdateStrategy;
use voxel_audio::SoundMix;
use voxel_game::SavedSettings;
use voxel_render::{
    AntiAliasing, CloudQuality, HorizonDistance, ShadowMapSize, TerrainLighting,
};
use voxel_ui::{AudioSettings, GameSettings, ShaderPreset};

/// Marks the re-run child process and names its config directory.
const CHILD: &str = "VOXEL_SETTINGS_FILE_CHILD";

/// A custom shader preset with a non-finite bloom value.
const FILE: &str = r#"[game]
fov = 70.0
render_distance = 8

[game.shaders]
enabled = true
preset = "Low"
custom = true

[game.shaders.options.post]
bloom = nan

[game.shaders.options.lighting]
terrain = "Ashikhmin"
local_shadows = true

[game.shaders.options.atmosphere]
clouds = "High"
horizon = "Long"

[game.avatar]
model = "pack/jk.zip"

[game.avatar.configs.default]
"v.roaming.red_bow_headdress" = 0.0
"#;

/// Keep valid hand-edited preferences and repair non-finite values.
#[test]
fn hand_edited_settings_load() {
    let config = std::env::temp_dir()
        .join(format!("voxel-settings-file-{}", std::process::id()));
    let status = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "load_in_private_config",
            "--ignored",
            "--nocapture",
        ])
        .env(CHILD, &config)
        .env("XDG_CONFIG_HOME", &config)
        .status()
        .unwrap();
    let _ = std::fs::remove_dir_all(&config);
    assert!(status.success(), "child test failed: {status}");
}

/// The child half of [`hand_edited_settings_load`]; does nothing unless its parent
/// set a private config directory.
#[test]
#[ignore = "runs inside hand_edited_settings_load's private config directory"]
fn load_in_private_config() {
    let Some(config) = std::env::var_os(CHILD).map(PathBuf::from) else {
        return;
    };
    let dir = config.join("voxel-horizon");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("settings.toml"), FILE).unwrap();

    // Rebuild the real plugin for each restart without a window, renderer or audio device.
    let restart = || {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .insert_resource(TimeUpdateStrategy::ManualDuration(
                Duration::from_millis(200),
            ))
            .register_type::<GameSettings>()
            .init_resource::<GameSettings>()
            .init_resource::<voxel_render::AutoProfile>()
            .init_resource::<voxel_render::ShaderOptions>()
            .init_resource::<voxel_world::StreamingConfig>()
            .add_plugins(SavedSettings);
        app
    };
    let mut app = restart();
    let settings = app.world().resource::<GameSettings>();
    assert_eq!(settings.audio, AudioSettings::default());
    assert!((settings.fov - 70.0).abs() < 1e-6, "fov {}", settings.fov);
    assert_eq!(settings.render_distance, 8);
    assert_eq!(settings.shaders.preset, ShaderPreset::Low);
    assert!(settings.shaders.custom);
    assert!(settings.shaders.enabled);
    let bloom = settings.shaders.options.post.bloom;
    assert!((0.0..=1.0).contains(&bloom), "bloom {bloom}");
    // Omitted shader options keep the low preset inexpensive.
    let options = &settings.shaders.options;
    assert_eq!(options.post.anti_aliasing, AntiAliasing::Off);
    assert!(!options.lighting.emission);
    assert_eq!(options.lighting.terrain, TerrainLighting::Ashikhmin);
    assert_eq!(options.features().terrain, TerrainLighting::Ashikhmin);
    assert!(options.lighting.local_shadows);
    assert_eq!(options.atmosphere.clouds, CloudQuality::High);
    assert_eq!(options.atmosphere.horizon, HorizonDistance::Long);
    assert_eq!(options.shadows.map_size, ShadowMapSize::S1024);
    // The player model and its per-model config values; the texture was left out.
    let avatar = &settings.avatar;
    assert_eq!(avatar.model, "pack/jk.zip");
    assert_eq!(avatar.texture, "");
    assert_eq!(
        avatar.configs["default"].get("v.roaming.red_bow_headdress"),
        Some(&0.0)
    );
    // A headless settings app can still update without SoundMix.
    app.update();
    let file = dir.join("settings.toml");
    // A partial table must merge over unity, including while the master is gated.
    std::fs::write(
        &file,
        format!("{FILE}\n[game.audio]\neffects = -0.25\nmuted = true\n"),
    )
    .unwrap();
    assert_eq!(
        restart().world().resource::<GameSettings>().audio,
        AudioSettings::builder().effects(0.).muted(true).build()
    );
    let edited = format!(
        "{FILE}\n[game.audio]\nmaster = 0.431\nambient = nan\neffects = -inf\nmusic = 2.0\n"
    );
    std::fs::write(&file, &edited).unwrap();
    let mut app = restart();
    app.init_resource::<SoundMix>();
    app.update();
    let settings = app.world().resource::<GameSettings>();
    assert_eq!(settings.avatar.model, "pack/jk.zip");
    assert_eq!(settings.render_distance, 8);
    assert_eq!(
        settings.audio,
        AudioSettings::builder()
            .master(0.431)
            .ambient(0.)
            .effects(0.)
            .build()
    );
    let mix = app.world().get_resource_ref::<SoundMix>().unwrap();
    assert_eq!(
        *mix,
        SoundMix::builder()
            .master(0.431)
            .ambient(0.)
            .effects(0.)
            .build()
    );
    let stamp = mix.last_changed();
    app.world_mut().resource_mut::<GameSettings>().language = "zh_cn".into();
    app.update();
    assert_eq!(
        app.world()
            .get_resource_ref::<SoundMix>()
            .unwrap()
            .last_changed(),
        stamp
    );

    // Both a long drag and an immediate exit save the latest value, including while muted.
    for i in 1..=10 {
        let mut settings = app.world_mut().resource_mut::<GameSettings>();
        settings.audio.muted = true;
        settings.audio.ambient = i as f32 / 20.;
        app.update();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), edited);
    }
    assert_eq!(
        *app.world().resource::<SoundMix>(),
        SoundMix::builder()
            .master(0.)
            .ambient(0.5)
            .effects(0.)
            .build()
    );
    for _ in 0..6 {
        app.update();
    }
    // The timer uses Bevy's clock; the asynchronous replacement runs on a real IO worker.
    let deadline = Instant::now() + Duration::from_secs(5);
    while std::fs::read_to_string(&file).unwrap() == edited {
        assert!(
            Instant::now() < deadline,
            "deferred settings were never saved"
        );
        std::thread::yield_now();
    }
    let mut app = restart();
    let saved = app.world().resource::<GameSettings>();
    assert_eq!(saved.language, "zh_cn");
    assert_eq!(
        saved.audio,
        AudioSettings::builder()
            .master(0.431)
            .ambient(0.5)
            .effects(0.)
            .muted(true)
            .build()
    );
    app.update();
    app.world_mut().resource_mut::<GameSettings>().audio =
        AudioSettings::builder().music(0.26).build();
    app.world_mut().write_message(AppExit::Success);
    app.update();
    assert_eq!(
        restart().world().resource::<GameSettings>().audio,
        AudioSettings::builder().music(0.26).build()
    );
}
