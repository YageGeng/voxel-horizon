//! Per-launch overrides for the world and terrain renderer.

use bevy::app::{App, Plugins};
use std::ffi::OsString;
use voxel_assets::{AfterLoading, GameState, WorldSeed};
use voxel_world::{FaceCulling, SaveRoot, TerrainOrder};

/// World and renderer overrides parsed before engine startup.
#[derive(Default)]
pub struct LaunchOptions {
    seed: Option<WorldSeed>,
    terrain: Option<(TerrainOrder, FaceCulling)>,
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
            app.insert_resource(seed);
        }
        if let Some((order, culling)) = self.terrain {
            app.insert_resource(order).insert_resource(culling);
        }
        app
    }

    /// Reads flags in order so the last explicit choice for each setting wins.
    ///
    /// # Errors
    /// Returns a message when a seed is missing or is not a signed 32-bit integer.
    pub fn parse(
        mut args: impl Iterator<Item = OsString>,
    ) -> Result<Self, String> {
        const INVALID_SEED: &str =
            "--seed expects a signed 32-bit integer (for example, --seed 42)";
        let mut options = Self::default();
        while let Some(arg) = args.next() {
            let seed = match arg.to_string_lossy().as_ref() {
                "--native-terrain" => {
                    options.terrain =
                        Some((TerrainOrder::Native, FaceCulling::Disabled));
                    continue;
                },
                "--face-culling" => {
                    options.terrain =
                        Some((TerrainOrder::Near, FaceCulling::Enabled));
                    continue;
                },
                "--seed" => {
                    args.next().ok_or(INVALID_SEED)?.to_string_lossy().parse()
                },
                flag if let Some(value) = flag.strip_prefix("--seed=") => {
                    value.parse()
                },
                _ => continue,
            };
            options.seed = Some(WorldSeed(
                seed.map_err(|error| format!("{INVALID_SEED}: {error}"))?,
            ));
        }
        Ok(options)
    }
}
