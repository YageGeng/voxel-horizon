//! Shared user interface: the title screen, settings, and widgets.

mod modal;
mod settings;
mod text;
pub mod theme;
mod title;

use bevy::prelude::*;
use bevy::render::{ExtractSchedule, RenderApp};
use bevy::ui_render::RenderUiSystems;

pub use modal::{CloseScreen, OpenAvatarScreen, SettingsPage};
pub use settings::{
    AudioSettings, AvatarSettings, CycleClick, GameSettings, LocalizedText,
    SettingsPanel, SettingsUi, ShaderPanel, ShaderPreset, ShaderSettings, Skin,
};
// Dispatch a pending connection before the title builds its next frame.
pub use title::{TitleContent, TitlePlugin};

/// Installs the title screen, settings panels, and localization.
pub struct VoxelUiPlugin;

impl Plugin for VoxelUiPlugin {
    /// Installs the shared UI and aligns text when the app has a renderer.
    fn build(&self, app: &mut App) {
        app.add_plugins((SettingsUi, TitlePlugin));
        if let Some(render) = app.get_sub_app_mut(RenderApp) {
            render.add_systems(
                ExtractSchedule,
                Self::align_glyphs.after(RenderUiSystems::ExtractText),
            );
            tracing::debug!("enabled pixel alignment for UI text and shadows");
        }
    }
}

/// Network session controls available to title screens when a client transport is installed.
#[derive(Default, Resource)]
pub struct MultiplayerMenu {
    pub name: String,
    pub notice: Option<String>,
    pub connecting: bool,
}

/// Keep the title modal until the integrated host releases its unsaved simulation.
#[derive(Resource)]
pub struct UnsavedProgress {
    pub last_generation: Option<u64>,
    pub reason: String,
}

/// An explicit response to a failed exit save, consumed once by the server owner.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Resource)]
pub enum SaveDecision {
    Retry,
    Discard,
}

/// Keep the title active through the handshake and installation of the spawn neighborhood.
#[derive(Resource)]
pub enum ConnectionStatus {
    World {
        name: String,
        seed: i32,
        preparation: std::sync::Arc<voxel_world::WorldPreparation>,
    },
    Server(std::net::SocketAddr),
    Receiving {
        name: String,
        seed: i32,
        view_radius: u8,
        percent: u8,
    },
}

/// Signal the client before it can install the result of an abandoned connection.
#[derive(Resource, Default)]
pub struct CancelConnection;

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
