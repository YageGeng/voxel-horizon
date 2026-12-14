//! Light the voxel materials add or take beyond the sun and sky: light sources held in the
//! hands, colored block light, and screen-space ambient occlusion.

mod colored;
mod held;
mod occlusion;

use bevy::prelude::*;
use bevy::render::RenderApp;
use bevy::render::extract_component::ExtractComponentPlugin;
use bevy::render::extract_resource::ExtractResourcePlugin;
use voxel_assets::Blocks;

use colored::ColoredLightFlood;
pub use colored::{
    ColoredLightImage, ColoredLightUploads, ColoredLightVolume, LightCodes,
    StateLight,
};
pub(crate) use held::HeldLightBuffer;
pub use held::{HandLight, HeldLight};
use occlusion::OcclusionPipeline;
pub use occlusion::ScreenSpaceOcclusion;

/// Keeps the held light buffer in step with [`HeldLight`], feeds colored light to the render
/// world, and registers the occlusion passes.
pub(crate) struct LightingPlugin;

impl Plugin for LightingPlugin {
    /// In `Last`, after gameplay wrote this frame's [`HeldLight`] and before extraction:
    /// rewrites the buffer the voxel materials bind when the light changed. Cameras with
    /// [`ScreenSpaceOcclusion`] reach the render world, which draws their occlusion.
    fn build(&self, app: &mut App) {
        app.add_plugins((
            ExtractComponentPlugin::<ScreenSpaceOcclusion>::default(),
            ExtractResourcePlugin::<ColoredLightUploads>::default(),
        ))
        .init_resource::<ColoredLightUploads>()
        .add_systems(
            Update,
            ColoredLightVolume::follow_options.run_if(
                resource_exists::<crate::ShaderOptions>
                    .and_then(resource_exists::<Blocks>)
                    .and_then(
                        resource_changed::<crate::ShaderOptions>
                            .or_eager(resource_changed::<Blocks>),
                    ),
            ),
        )
        .add_systems(
            Last,
            (
                // After the window moved this frame, so the materials learn where it lies,
                // and before the drain, which waits for the image.
                ColoredLightImage::follow.run_if(
                    resource_exists::<ColoredLightImage>
                        .and_then(resource_exists::<crate::VoxelMaterials>),
                ),
                ColoredLightVolume::drain,
            )
                .chain(),
        );
        if let Some(render) = app.get_sub_app_mut(RenderApp) {
            OcclusionPipeline::register(render);
            ColoredLightFlood::register(render);
        }
        app.init_resource::<held::ShadowFocus>().add_systems(
            PostUpdate,
            held::ShadowFocus::project
                .after(crate::RenderSet::Hands)
                .after(crate::RenderSet::Sky)
                .before(bevy::transform::TransformSystems::Propagate)
                .run_if(in_state(voxel_core::GameState::InGame)),
        );
        app.init_resource::<HeldLight>().add_systems(
            Last,
            HeldLightBuffer::follow.run_if(
                resource_exists::<HeldLightBuffer>.and_then(
                    resource_changed::<HeldLight>
                        .or_eager(resource_changed::<held::ShadowFocus>)
                        .or_eager(resource_added::<HeldLightBuffer>),
                ),
            ),
        );
    }
}
