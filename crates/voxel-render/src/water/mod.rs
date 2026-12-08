//! Integrates light through streamed water volumes after the scene depth and color are available.

mod pass;
mod pipeline;
pub(crate) mod scene;
mod transparency;
mod tree;

use std::sync::Arc;

use bevy::core_pipeline::{
    Core3dSystems,
    core_3d::{main_opaque_pass_3d, main_transparent_pass_3d},
    prepass::ViewPrepassTextures,
    schedule::Core3d,
};
use bevy::prelude::*;
use bevy::render::RenderApp;
use bevy::render::extract_component::ExtractComponentPlugin;
use bevy::render::extract_resource::ExtractResourcePlugin;
use bevy::render::render_resource::TextureUsages;
use bevy::render::renderer::{RenderContext, ViewQuery};
use bevy::render::view::ViewDepthStencilTexture;
use pipeline::WaterPipeline;
pub use pipeline::{WaterPixelEstimates, WaterSceneBindings};
use scene::WaterScene;
use voxel_mesh::WaterVolume;

use crate::CameraEnvironment;

/// A chunk's disjoint world-space water boxes. Replaced together with its visual mesh.
#[derive(Clone, Component, Debug)]
pub struct WaterRegion(Arc<[WaterVolume]>);

impl From<Vec<WaterVolume>> for WaterRegion {
    /// Shares the mesher's lit optical volumes with the scene hierarchy.
    fn from(boxes: Vec<WaterVolume>) -> Self {
        Self(boxes.into())
    }
}

impl From<Vec<voxel_block::Aabb>> for WaterRegion {
    /// Preserves daylight for external callers supplying geometry alone.
    fn from(boxes: Vec<voxel_block::Aabb>) -> Self {
        Self(boxes.into_iter().map(WaterVolume::from).collect())
    }
}

/// Installs the water pass and requests sampleable depth before camera targets are created.
pub(crate) struct WaterPlugin;

impl WaterPlugin {
    /// Enables depth sampling on world cameras, including newly replaced camera settings.
    fn enable_depth(
        mut cameras: Query<
            '_,
            '_,
            (Entity, &mut Camera3d),
            With<CameraEnvironment>,
        >,
    ) {
        let binding = TextureUsages::TEXTURE_BINDING.bits();
        for (entity, mut camera) in &mut cameras {
            // Only a missing usage should mark Camera3d as changed for extraction.
            if camera.depth_texture_usages.0 & binding == 0 {
                camera.depth_texture_usages.0 |= binding;
                tracing::debug!(
                    "enabled water depth sampling for camera {}",
                    entity
                );
            }
        }
    }

    /// Copies the opaque scene's depth into the view's depth prepass texture, where water
    /// surfaces drawn in the transparent pass find the bed behind them. Terrain stays out of
    /// the prepass itself, so this is the copy Bevy makes after it, moved past the terrain.
    fn copy_bed_depth(
        view: ViewQuery<
            '_,
            '_,
            (&ViewDepthStencilTexture, &ViewPrepassTextures),
        >,
        mut ctx: RenderContext<'_, '_>,
    ) {
        let (depth, prepass) = view.into_inner();
        let Some(bed) = &prepass.depth else {
            return;
        };
        ctx.command_encoder().copy_texture_to_texture(
            depth.texture().as_image_copy(),
            bed.texture.texture.as_image_copy(),
            prepass.size,
        );
    }
}

impl Plugin for WaterPlugin {
    /// Extracts camera and chunk state and schedules water after the scene pass.
    fn build(&self, app: &mut App) {
        app.add_plugins((
            ExtractResourcePlugin::<WaterScene>::default(),
            ExtractResourcePlugin::<crate::BiomeMap>::default(),
            ExtractComponentPlugin::<CameraEnvironment>::default(),
        ))
        .add_systems(PostUpdate, Self::enable_depth)
        .add_systems(
            Last,
            WaterScene::update.run_if(resource_exists::<WaterScene>),
        );
        if let Some(render) = app.get_sub_app_mut(RenderApp) {
            WaterPipeline::register(render);
            transparency::WaterPassOrder::register(render);
            render.add_systems(
                Core3d,
                Self::copy_bed_depth
                    .after(main_opaque_pass_3d)
                    .before(main_transparent_pass_3d)
                    .in_set(Core3dSystems::MainPass),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Water cameras require sampleable depth however their components are assembled.
    #[test]
    fn depth_sampling_supports_both_component_orders() {
        let mut app = App::new();
        app.add_plugins(WaterPlugin);
        let camera_first = app.world_mut().spawn(Camera3d::default()).id();
        let environment_first =
            app.world_mut().spawn(CameraEnvironment::default()).id();
        let unrelated = app.world_mut().spawn(Camera3d::default()).id();
        app.update();

        app.world_mut()
            .entity_mut(camera_first)
            .insert(CameraEnvironment::default());
        app.world_mut()
            .entity_mut(environment_first)
            .insert(Camera3d::default());
        app.update();

        let usage = |id| {
            TextureUsages::from(
                app.world()
                    .get::<Camera3d>(id)
                    .unwrap()
                    .depth_texture_usages,
            )
        };
        let sampled =
            TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING;
        assert_eq!(usage(camera_first), sampled);
        assert_eq!(usage(environment_first), sampled);
        assert_eq!(usage(unrelated), TextureUsages::RENDER_ATTACHMENT);
    }

    /// Replacing camera settings restores sampling and preserves authored usage flags.
    #[test]
    fn camera_replacement_restores_only_missing_depth_usage() {
        let mut app = App::new();
        app.add_plugins(WaterPlugin);
        let id = app
            .world_mut()
            .spawn((Camera3d::default(), CameraEnvironment::default()))
            .id();
        app.update();
        let camera = app.world().get::<Camera3d>(id).unwrap();
        assert!(
            TextureUsages::from(camera.depth_texture_usages)
                .contains(TextureUsages::TEXTURE_BINDING)
        );

        let authored =
            TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC;
        app.world_mut().entity_mut(id).insert(Camera3d {
            depth_texture_usages: authored.into(),
            ..default()
        });
        app.update();

        let sampled = authored | TextureUsages::TEXTURE_BINDING;
        let camera = app.world().get::<Camera3d>(id).unwrap();
        assert_eq!(TextureUsages::from(camera.depth_texture_usages), sampled);

        // A camera that already supports sampling must keep its original change tick.
        app.world_mut().entity_mut(id).insert(Camera3d {
            depth_texture_usages: sampled.into(),
            ..default()
        });
        let last_changed = |app: &App| {
            app.world()
                .entity(id)
                .get_ref::<Camera3d>()
                .unwrap()
                .last_changed()
        };
        let authored_tick = last_changed(&app);
        app.update();
        app.update();
        assert_eq!(last_changed(&app), authored_tick);
    }
}
