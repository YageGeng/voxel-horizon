//! Integrates light through streamed water volumes after the scene depth and color are available.

mod pipeline;
pub(crate) mod scene;
mod transparency;
mod tree;

use std::sync::Arc;

use bevy::camera::primitives::Aabb;
use bevy::prelude::*;
use bevy::render::extract_component::{
    ExtractComponent, ExtractComponentPlugin,
};
use bevy::render::extract_resource::ExtractResourcePlugin;
use bevy::render::render_resource::{
    Buffer, BufferUsages, RawBufferVec, TextureUsages,
};
use bevy::render::renderer::{RenderDevice, RenderQueue};
use bevy::render::{Render, RenderApp, RenderSystems};
use pipeline::WaterPipeline;
use scene::WaterScene;

use crate::CameraEnvironment;

/// A chunk's disjoint world-space water boxes. Replaced together with its visual mesh.
#[derive(Clone, Component, Debug, ExtractComponent)]
#[extract_app(RenderApp)]
#[extract_component_filter(Changed<Self>)]
#[extract_component_sync_target((Self, WaterInstances))]
pub struct WaterRegion(Arc<[voxel_block::Aabb]>);

impl From<Vec<voxel_block::Aabb>> for WaterRegion {
    /// Shares one immutable worker result between the main and render worlds.
    fn from(boxes: Vec<voxel_block::Aabb>) -> Self {
        Self(boxes.into())
    }
}

/// Immutable GPU instances for one chunk; the bounds allow per-view frustum culling.
#[derive(Component)]
pub struct WaterInstances {
    buffer: Buffer,
    count: u32,
    bounds: Aabb,
}

impl WaterInstances {
    /// Uploads bounds once per mesh revision. Dry and unloaded chunks release their buffers.
    fn upload(
        mut commands: Commands<'_, '_>,
        regions: Query<'_, '_, (Entity, &WaterRegion), Changed<WaterRegion>>,
        device: Res<'_, RenderDevice>,
        queue: Res<'_, RenderQueue>,
    ) {
        for (entity, region) in &regions {
            let Some(mut bounds) = region.0.first().copied() else {
                commands.entity(entity).remove::<Self>();
                continue;
            };
            let mut instances = RawBufferVec::new(BufferUsages::VERTEX);
            for b in &*region.0 {
                bounds = bounds.union(b);
                instances.push([b.min.to_array(), b.max.to_array()]);
            }
            instances.write_buffer(&device, &queue);
            if let Some(buffer) = instances.buffer() {
                commands.entity(entity).insert(Self {
                    buffer: buffer.clone(),
                    count: instances.len() as u32,
                    bounds: Aabb::from_min_max(bounds.min, bounds.max),
                });
            }
        }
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
}

impl Plugin for WaterPlugin {
    /// Extracts camera and chunk state and schedules water after the scene pass.
    fn build(&self, app: &mut App) {
        app.add_plugins((
            ExtractResourcePlugin::<WaterScene>::default(),
            ExtractComponentPlugin::<CameraEnvironment>::default(),
            ExtractComponentPlugin::<WaterRegion>::default(),
        ))
        .add_systems(PostUpdate, Self::enable_depth)
        .add_systems(
            Last,
            WaterScene::update.run_if(resource_exists::<WaterScene>),
        );
        if let Some(render) = app.get_sub_app_mut(RenderApp) {
            render.add_systems(
                Render,
                WaterInstances::upload.in_set(RenderSystems::PrepareResources),
            );
            WaterPipeline::register(render);
            transparency::WaterPassOrder::register(render);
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
