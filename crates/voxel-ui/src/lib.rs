//! Shared user interface: the title screen, settings, and widgets.

mod modal;
mod settings;
pub mod theme;
mod title;

use bevy::prelude::*;

pub use modal::{CloseScreen, OpenAvatarScreen, SettingsPage};
pub use settings::{
    AvatarSettings, CycleClick, GameSettings, LocalizedText, SettingsPanel,
    SettingsUi, ShaderPanel, ShaderPreset, ShaderSettings, Skin,
};
pub use title::TitlePlugin;

/// Installs the title screen, settings panels, and localization.
pub struct VoxelUiPlugin;

impl Plugin for VoxelUiPlugin {
    /// Initializes settings and translations before installing the title screen.
    fn build(&self, app: &mut App) {
        app.add_plugins((SettingsUi, TitlePlugin));
    }
}
