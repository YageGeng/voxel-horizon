//! Loading `settings.toml` written by an older version or edited by hand.
//!
//! The settings plugin reads the file from the user's config directory, which only the
//! environment chooses. The parent test therefore re-runs this binary with a private
//! `XDG_CONFIG_HOME`, so no test ever reads or writes the player's real settings.

use std::path::PathBuf;
use std::process::Command;

use bevy::prelude::*;
use voxel_game::SavedSettings;
use voxel_player::{GameSettings, ShaderPreset};
use voxel_render::{AntiAliasing, ShadowMapSize};

/// Marks the re-run child process and names its config directory.
const CHILD: &str = "VOXEL_SETTINGS_FILE_CHILD";

/// A file from before shader presets, plus a hand-edited custom preset with a NaN.
const FILE: &str = r#"[game]
graphics = "High"
fov = 70.0
render_distance = 8

[game.shaders]
preset = "Low"
custom = true

[game.shaders.options.post]
bloom = nan

[game.avatar]
model = "pack/jk.zip"

[game.avatar.configs.default]
"v.roaming.red_bow_headdress" = 0.0
"#;

/// The old `graphics` key is ignored, other preferences survive, and the custom preset loads
/// with its NaN repaired.
#[test]
fn hand_edited_and_legacy_files_load() {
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

/// The child half of [`hand_edited_and_legacy_files_load`]; does nothing unless its parent
/// set a private config directory.
#[test]
#[ignore = "runs inside hand_edited_and_legacy_files_load's private config directory"]
fn load_in_private_config() {
    let Some(config) = std::env::var_os(CHILD).map(PathBuf::from) else {
        return;
    };
    let dir = config.join("voxel-horizon");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("settings.toml"), FILE).unwrap();

    let mut app = App::new();
    app.add_plugins(MinimalPlugins)
        .register_type::<GameSettings>()
        .init_resource::<GameSettings>()
        .add_plugins(SavedSettings);
    let settings = app.world().resource::<GameSettings>();
    assert!((settings.fov - 70.0).abs() < 1e-6, "fov {}", settings.fov);
    assert_eq!(settings.render_distance, 8);
    assert_eq!(settings.shaders.preset, ShaderPreset::Low);
    assert!(settings.shaders.custom);
    // Files from before the shaders switch keep shaders on.
    assert!(settings.shaders.enabled);
    let bloom = settings.shaders.options.post.bloom;
    assert!((0.0..=1.0).contains(&bloom), "bloom {bloom}");
    // Keys the file leaves out take the cheapest values, so options added by later versions
    // never put costly effects on a hand-tuned low preset.
    let options = &settings.shaders.options;
    assert_eq!(options.post.anti_aliasing, AntiAliasing::Off);
    assert!(!options.lighting.emission);
    assert_eq!(options.shadows.map_size, ShadowMapSize::S1024);
    // The player model and its per-model config values; the texture was left out.
    let avatar = &settings.avatar;
    assert_eq!(avatar.model, "pack/jk.zip");
    assert_eq!(avatar.texture, "");
    assert_eq!(
        avatar.configs["default"].get("v.roaming.red_bow_headdress"),
        Some(&0.0)
    );
}
