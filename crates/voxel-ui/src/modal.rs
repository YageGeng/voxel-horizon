//! Requests sent by UI controls to the app that owns the active screen.

use bevy::prelude::*;

/// Closes the active screen and restores the input it held.
#[derive(Event)]
pub struct CloseScreen;

/// Switches the open settings screen to another page while keeping the pointer.
#[derive(Clone, Copy, Debug, Eq, Event, PartialEq)]
pub enum SettingsPage {
    /// The main settings.
    Main,
    /// The shader settings.
    Shaders,
    /// Local volume and mute share the settings screen's pointer capture.
    Audio,
}

/// Opens the player model picker from settings or a keyboard shortcut.
#[derive(Event)]
pub struct OpenAvatarScreen;
