//! Handles kept alive while content loads.

use std::time::Instant;

use bevy::asset::{Handle, LoadedFolder};
use bevy::prelude::*;

use crate::assemble::{ContentAssets, LoadStatus};
use crate::path::ContentKind;
use voxel_state::{AfterLoading, GameState};

use crate::ContentFailure;

/// The content folder handle, kept alive while it loads, plus the load
/// start time.
#[derive(Debug, Resource)]
pub(crate) struct LoadingHandles {
    pub(crate) content: Handle<LoadedFolder>,
    pub(crate) started: Instant,
}

impl LoadingHandles {
    /// Starts loading the whole content pack.
    pub(crate) fn start(
        mut commands: Commands<'_, '_>,
        server: Res<'_, AssetServer>,
    ) {
        tracing::info!("loading content pack `{}/`", ContentKind::ROOT);
        commands.insert_resource(LoadingHandles {
            content: server.load_folder(ContentKind::ROOT),
            started: Instant::now(),
        });
    }

    /// Once everything loaded, assembles content resources and enters
    /// `InGame`, or the state [`AfterLoading`] names; any failure is logged and exits the
    /// app with an error.
    pub(crate) fn finish(
        mut commands: Commands<'_, '_>,
        handles: Option<Res<'_, LoadingHandles>>,
        after: Option<Res<'_, AfterLoading>>,
        mut assets: ContentAssets<'_>,
        mut next: ResMut<'_, NextState<GameState>>,
        mut exit: MessageWriter<'_, AppExit>,
    ) {
        let Some(handles) = handles else {
            return;
        };
        let result = match assets.status(&handles) {
            LoadStatus::Loading => return,
            LoadStatus::Failed(err) => Err(err),
            LoadStatus::Ready => assets.assemble(&handles),
        };
        // Loaded files are copied into the resources; drop their handles.
        commands.remove_resource::<LoadingHandles>();
        match result {
            Ok(content) => {
                tracing::info!(
                    "content loaded: {} in {} ms",
                    content.stats,
                    handles.started.elapsed().as_millis()
                );
                commands.insert_resource(content.blocks);
                commands.insert_resource(content.items);
                commands.insert_resource(content.recipes);
                commands.insert_resource(content.knapping);
                commands.insert_resource(content.textures);
                commands.insert_resource(content.icons);
                commands.insert_resource(content.worldgen);
                commands.insert_resource(content.hotbar);
                commands.insert_resource(content.translations);
                commands.insert_resource(content.sounds);
                next.set(after.map_or(GameState::InGame, |after| after.0));
            },
            Err(err) => {
                tracing::error!("content loading failed: {}", err);
                commands.insert_resource(ContentFailure(err.to_string()));
                exit.write(AppExit::error());
            },
        }
    }
}
