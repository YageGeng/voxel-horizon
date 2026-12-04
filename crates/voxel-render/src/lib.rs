//! Voxel rendering: array-texture material, mesh conversion and the sky.

mod biome_map;
mod environment;
mod material;
mod mesh;
mod mining;
mod water;

use bevy::pbr::MaterialPlugin;
use bevy::prelude::*;
use voxel_assets::GameState;

pub use biome_map::BiomeMap;
pub use environment::{CameraEnvironment, TerrainFog, TerrainQuality};
pub use material::{DebugView, VoxelExt, VoxelMaterial, VoxelMaterials};
pub use mesh::{
    FaceDirections, FaceRanges, IndexRuns, IntoEditableMesh, MeshBuffersExt,
    MissingPaint, PACKED_VERTEX, SortableMesh, TerrainFaces,
};
pub use mining::{CrackTarget, MiningCracks};
pub use water::{WaterPixelEstimates, WaterRegion};

/// Systems that prepare render resources when the world starts.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, SystemSet)]
pub enum RenderSet {
    /// Creates [`VoxelMaterials`] and the environment.
    Materials,
}

/// Registers the voxel material and sets up materials and the sky on
/// entering `InGame`.
pub struct VoxelRenderPlugin;

impl Plugin for VoxelRenderPlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins((
            MaterialPlugin::<VoxelMaterial>::default(),
            mining::MiningOverlayPlugin,
            water::WaterPlugin,
            environment::SkyProbePlugin,
        ))
        .add_systems(
            OnEnter(GameState::InGame),
            (VoxelMaterials::create, CameraEnvironment::spawn_sky)
                .in_set(RenderSet::Materials),
        )
        .add_systems(
            Update,
            TerrainQuality::apply
                .run_if(resource_exists_and_changed::<TerrainQuality>),
        );
    }
}
