//! The seeded shoreline and sediment visible to the capture camera.
use bevy::{camera::RenderTarget, ecs::system::SystemParam, prelude::*};
use voxel_render::CameraEnvironment;
use voxel_world::{
    Generator, ReadVoxels, StreamingAnchor, StreamingStats, VoxelReader,
};

/// Loaded terrain used to qualify the capture before its first GPU sample.
#[derive(SystemParam)]
pub(super) struct Coast<'w, 's> {
    pub(super) streaming: Res<'w, StreamingStats>,
    generator: Res<'w, Generator>,
    voxels: VoxelReader<'w, 's>,
}

impl Coast<'_, '_> {
    pub(super) const EYE: Vec3 = Vec3::new(-1150., 71., -345.);
    pub(super) const TARGET: Vec3 = Vec3::new(-1141.5, 48., -305.5);
    pub(super) const SEED: i32 = 20261128;

    /// Frame the validated transect with the streaming anchor on the offscreen camera.
    pub(super) fn camera(target: Handle<Image>) -> impl Bundle {
        (
            Camera3d::default(),
            CameraEnvironment::bundle(),
            StreamingAnchor,
            RenderTarget::Image(target.into()),
            Transform::from_translation(Self::EYE)
                .looking_at(Self::TARGET, Vec3::Y),
        )
    }

    /// Checks the resident blocks in the photographed transect, including the wet edge and dry beach.
    pub(super) fn validate(&self) -> Result<(), String> {
        let seed = self.generator.0.config().seed;
        if seed != Self::SEED {
            return Err(format!("expected seed {}, got {seed}", Self::SEED));
        }
        let view = self.voxels.view();
        let registry = self.voxels.registry();
        Self::check_transect(|cell| {
            view.block(cell).map(|id| registry.block_of(id).name.path())
        })
    }

    /// Verifies the bed, the entire water column and its exposed surface on both sides of the shore.
    pub(super) fn check_transect<'a>(
        block: impl Fn(IVec3) -> Option<&'a str>,
    ) -> Result<(), String> {
        for (x, bed, material) in [
            (-1153, 43, "gravel"),
            (-1152, 43, "gravel"),
            (-1146, 45, "dirt"),
            (-1134, 47, "sand"),
            (-1133, 48, "sand"),
        ] {
            for y in bed..=49 {
                let cell = IVec3::new(x, y, -306);
                let expected = if y == bed {
                    material
                } else if y <= 48 {
                    "water"
                } else {
                    "air"
                };
                let actual = block(cell);
                if actual != Some(expected) {
                    return Err(format!(
                        "at {cell} expected {expected}, found {actual:?}"
                    ));
                }
            }
        }
        Ok(())
    }
}
