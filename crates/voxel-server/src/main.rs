//! Standalone QUIC server entry point.

use bevy::app::{AppExit, TerminalCtrlCHandlerPlugin};
use clap::Parser;
use std::{
    error::Error,
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::Arc,
};
use voxel_assets::ContentRules;
use voxel_net::QuicServer;
use voxel_server::{ServerConfig, ServerTransport};
use voxel_world::{Level, WorldSave};

/// Command-line launch options for the dedicated headless server.
#[derive(Debug, Parser, typed_builder::TypedBuilder)]
#[command(name = "voxel-server", about = "Headless Voxel Horizon QUIC server")]
struct Cli {
    /// UDP address and port to bind the QUIC listener on.
    #[arg(long, default_value = "127.0.0.1:25565")]
    bind: SocketAddr,
    /// Use the same full 32-bit seed range as the client.
    #[arg(long, default_value_t = 0, allow_negative_numbers = true, value_parser = Level::numeric_seed)]
    seed: i32,
    /// Optional world save directory to open or create.
    #[arg(long)]
    #[builder(default)]
    world: Option<PathBuf>,
    /// Directory containing operator-installed YSM model archives.
    #[arg(long)]
    #[builder(default)]
    models: Option<PathBuf>,
    /// Content pack directory containing block, item and worldgen rules.
    #[arg(long, default_value = Cli::DEFAULT_CONTENT)]
    content: PathBuf,
    /// Maximum horizontal chunk streaming radius per client.
    #[arg(long, default_value_t = 8)]
    radius: u8,
    /// Display name of the hosted world.
    #[arg(long, default_value = "Voxel Horizon")]
    name: String,
}

impl Cli {
    /// Default workspace content pack path relative to this crate.
    const DEFAULT_CONTENT: &str =
        concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/content");

    /// Opens an existing world save or creates a fresh one at the configured directory.
    fn open_save(
        &self,
        rules: &ContentRules,
    ) -> Result<Option<WorldSave>, Box<dyn Error>> {
        self.world
            .as_ref()
            .map(|dir| {
                let blocks = Arc::clone(&rules.blocks.0);
                // Never resolve links in the open-or-create probe. Let the loader
                // diagnose inaccessible entries, including dangling or looping links.
                let present = |name: &str| {
                    !dir.join(name).symlink_metadata().is_err_and(|error| {
                        error.kind() == std::io::ErrorKind::NotFound
                    })
                };
                if present("checkpoint.json") || present("level.json") {
                    Ok(WorldSave::open(dir.clone(), blocks)?)
                } else {
                    Ok(WorldSave::create(
                        dir.clone(),
                        &Level::builder()
                            .name(self.name.clone())
                            .seed(self.seed)
                            .build(),
                        blocks,
                    )?)
                }
            })
            .transpose()
    }

    /// Loads content, binds the QUIC listener and starts the headless server loop.
    fn run(self) -> Result<AppExit, Box<dyn Error>> {
        let rules = ContentRules::load_dir(Path::new(&self.content))?;
        let server = QuicServer::bind(self.bind)?;
        let save = self.open_save(&rules)?;
        let config = ServerConfig::builder()
            .world_name(self.name)
            .seed(self.seed)
            .view_radius(self.radius)
            .models_dir(self.models)
            .save(save)
            .build();
        let bound = server.local_addr();
        let mut app =
            config.into_app(rules, ServerTransport::Dedicated(server))?;
        // MinimalPlugins has no tracing subscriber. Integrated servers share the client's logger.
        app.add_plugins((
            bevy::log::LogPlugin::default(),
            TerminalCtrlCHandlerPlugin,
        ));
        println!("Listening on {bound}");
        // A clean SIGINT keeps Bevy's 130. A refused shutdown checkpoint reports 1.
        Ok(app.run())
    }
}

/// Parses dedicated-server launch settings, opens the save and runs until interrupted.
fn main() -> Result<AppExit, Box<dyn Error>> {
    Cli::parse().run()
}
