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

/// Network session controls available to title screens when a client transport is installed.
#[derive(Default, Resource)]
pub struct MultiplayerMenu {
    pub name: String,
    pub notice: Option<String>,
    pub connecting: bool,
}

/// A title-screen or command-line request for the client transport.
#[derive(Resource)]
pub struct JoinRequest(pub std::net::SocketAddr);

/// Transfers exclusive ownership of the selected save to the integrated server.
#[derive(Resource)]
pub struct HostRequest(pub voxel_world::WorldSave);

/// Request to expose the current integrated world on a LAN port.
#[derive(Event)]
pub struct OpenToLanRequest;

/// Present only while the integrated server is available.
#[derive(Default, Resource)]
pub struct LanHostStatus {
    pub addr: Option<std::net::SocketAddr>,
    pub error: Option<String>,
}
