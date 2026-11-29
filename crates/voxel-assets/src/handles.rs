//! Handles kept alive while content loads.

use std::time::Instant;

use bevy::asset::{Handle, LoadedFolder, UntypedAssetId};
use bevy::prelude::*;
use typed_builder::TypedBuilder;

use crate::assemble::{ContentAssets, LoadStatus};
use crate::{ContentFailure, GameState, HotbarAsset, WorldgenAsset};

/// Root handles of every content file, plus the load start time.
#[derive(Debug, Resource, TypedBuilder)]
pub(crate) struct LoadingHandles {
    pub(crate) blocks: Handle<LoadedFolder>,
    pub(crate) models: Handle<LoadedFolder>,
    pub(crate) textures: Handle<LoadedFolder>,
    pub(crate) worldgen: Handle<WorldgenAsset>,
    pub(crate) hotbar: Handle<HotbarAsset>,
    pub(crate) started: Instant,
}

impl LoadingHandles {
    /// Ids of all root handles, for load-state checks.
    pub(crate) fn roots(&self) -> [UntypedAssetId; 5] {
        [
            self.blocks.id().untyped(),
            self.models.id().untyped(),
            self.textures.id().untyped(),
            self.worldgen.id().untyped(),
            self.hotbar.id().untyped(),
        ]
    }

    /// Starts loading every content folder and file.
    pub(crate) fn start(
        mut commands: Commands<'_, '_>,
        server: Res<'_, AssetServer>,
    ) {
        tracing::info!(
            "loading content: blocks/, models/, textures/blocks/, worldgen.ron, hotbar.ron"
        );
        commands.insert_resource(
            LoadingHandles::builder()
                .blocks(server.load_folder("blocks"))
                .models(server.load_folder("models"))
                .textures(server.load_folder("textures/blocks"))
                .worldgen(server.load("worldgen.ron"))
                .hotbar(server.load("hotbar.ron"))
                .started(Instant::now())
                .build(),
        );
    }

    /// Once everything loaded, assembles content resources and enters
    /// `InGame`; any failure is logged and exits the app with an error.
    pub(crate) fn finish(
        mut commands: Commands<'_, '_>,
        handles: Option<Res<'_, LoadingHandles>>,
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
                commands.insert_resource(content.textures);
                commands.insert_resource(content.worldgen);
                commands.insert_resource(content.hotbar);
                next.set(GameState::InGame);
            }
            Err(err) => {
                tracing::error!("content loading failed: {}", err);
                commands.insert_resource(ContentFailure(err.to_string()));
                exit.write(AppExit::error());
            }
        }
    }
}
