//! Per-launch overrides for the world and terrain renderer.

use bevy::app::{App, Plugins};
use clap::Parser;
use std::{ffi::OsString, net::SocketAddr};
use typed_builder::TypedBuilder;
use voxel_scene::{FaceCulling, TerrainOrder};
use voxel_state::{AfterLoading, GameState, WorldSeed};
use voxel_ui::JoinRequest;
use voxel_world::SaveRoot;

/// Optional launch-time display name applied after reading the persistent profile.
#[derive(bevy::prelude::Resource)]
pub(crate) struct LaunchName(pub String);

/// World and renderer overrides parsed before engine startup.
#[derive(Default, Parser, TypedBuilder)]
#[command(name = "voxel-game", args_override_self = true)]
pub struct LaunchOptions {
    /// Suggest a signed Horizon seed or an unsigned 32-bit seed on the create screen.
    #[arg(long, allow_negative_numbers = true, value_parser = voxel_world::Level::numeric_seed)]
    #[builder(default)]
    seed: Option<i32>,
    /// Use native terrain draw ordering.
    #[arg(long, overrides_with = "face_culling")]
    #[builder(default)]
    native_terrain: bool,
    /// Enable near-first terrain draws with directional face culling.
    #[arg(long, overrides_with = "native_terrain")]
    #[builder(default)]
    face_culling: bool,
    /// Join this server after content has loaded.
    #[arg(long)]
    #[builder(default)]
    connect: Option<SocketAddr>,
    /// Display name to use for multiplayer sessions.
    #[arg(long)]
    #[builder(default)]
    name: Option<String>,
}

impl LaunchOptions {
    /// Opens the world list when a save folder is available. Without one,
    /// survival starts in a transient world.
    pub fn into_survival_app<M>(
        self,
        plugins: impl Plugins<M>,
        saves: Option<SaveRoot>,
    ) -> App {
        let mut app = self.into_app(plugins);
        match saves {
            Some(root) => {
                tracing::info!("saved worlds live in {}", root.0.display());
                app.insert_resource(root)
                    .insert_resource(AfterLoading(GameState::Title));
            },
            None => tracing::warn!(
                "no data folder for saved worlds; this world will not be saved"
            ),
        }
        app
    }

    /// Applies launch overrides after plugin defaults and before the first content load.
    pub fn into_app<M>(self, plugins: impl Plugins<M>) -> App {
        let mut app = App::new();
        app.add_plugins(plugins);
        if let Some(seed) = self.seed {
            app.insert_resource(WorldSeed(seed));
        }
        // Clap resolves conflicting renderer switches in command-line order.
        if self.native_terrain {
            app.insert_resource(TerrainOrder::Native)
                .insert_resource(FaceCulling::Disabled);
        } else if self.face_culling {
            app.insert_resource(TerrainOrder::Near)
                .insert_resource(FaceCulling::Enabled);
        }
        if let Some(addr) = self.connect {
            app.insert_resource(JoinRequest(addr))
                .insert_resource(AfterLoading(GameState::Title));
        }
        if let Some(name) = self.name {
            app.insert_resource(LaunchName(name));
        }
        app
    }

    /// Reads flags in order so the last explicit choice for each setting wins.
    ///
    /// # Errors
    /// Returns clap diagnostics for invalid flags, seeds and socket addresses.
    pub fn parse(args: impl Iterator<Item = OsString>) -> Result<Self, String> {
        Self::try_parse_from(
            std::iter::once(OsString::from("voxel-game")).chain(args),
        )
        .map_err(|error| error.to_string())
    }
}
