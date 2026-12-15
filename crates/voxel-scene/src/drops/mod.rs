//! Presentation for active ground stacks.

mod lighting;
mod playback;
mod render;

use bevy::prelude::*;
use voxel_core::GameState;
use voxel_render::VoxelMaterials;
use voxel_world::{DropSimPlugin, DropSync};

use crate::lighting::ChunkLightingPlugin;
use lighting::ItemLight;
pub use lighting::LightFrom;
pub use playback::DropPlayback;
pub use render::{ItemModels, ItemPose, ItemRenderer, ItemVisual};

/// Installs simulation and rendering for dropped items, sharing the item models with held items.
pub struct DroppedItemPlugin;

impl Plugin for DroppedItemPlugin {
    /// Adds item attachment, interpolation and per-instance lighting after simulation.
    fn build(&self, app: &mut App) {
        if !app.is_plugin_added::<DropSimPlugin>() {
            app.add_plugins(DropSimPlugin);
        }
        app.add_plugins(ChunkLightingPlugin)
            .init_resource::<ItemModels>()
            .add_systems(OnExit(GameState::InGame), ItemModels::clear)
            .add_systems(
                Update,
                (
                    // Attach first so newly spawned tools use their model pose on frame one.
                    ItemModels::attach
                        .run_if(resource_exists::<VoxelMaterials>)
                        .run_if(resource_exists::<Assets<Mesh>>)
                        .run_if(resource_exists::<voxel_assets::Items>),
                    ItemModels::animate,
                )
                    .chain()
                    .after(DropSync)
                    .run_if(in_state(GameState::InGame)),
            )
            .add_systems(
                PostUpdate,
                // Resolve the holder's actual root in this frame, before Bevy
                // publishes visibility or releases unused chunk-light leases.
                ItemLight::sample
                    .after(bevy::transform::TransformSystems::Propagate)
                    .before(bevy::camera::visibility::VisibilitySystems::VisibilityPropagate)
                    .before(crate::lighting::LightDemand::maintain)
                    .run_if(in_state(GameState::InGame)),
            );
    }
}
