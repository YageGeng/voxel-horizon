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

// The camera and transect were surveyed on terrain revision 14.
const _: () = assert!(
    voxel_world::TERRAIN_REVISION == 14,
    "re-survey the shoreline camera and transect for the new terrain"
);

impl Coast<'_, '_> {
    pub(super) const EYE: Vec3 = Vec3::new(-1559., 151., -2847.);
    pub(super) const TARGET: Vec3 = Vec3::new(-1550.5, 128., -2807.5);
    pub(super) const SEED: i32 = 20261128;
    /// Row of the photographed transect, running from dry land at -X into the sea at +X.
    pub(super) const ROW: i32 = -2808;
    /// Column, bed height and bed block along [`Self::ROW`]. Beach gravel straddles the
    /// chunk seam at X=-1568, steps down to the waterline at sea level, then gives way to
    /// a sandy bed under deepening water.
    pub(super) const TRANSECT: [(i32, i32, &'static str); 7] = [
        (-1569, 129, "limestone_gravel"),
        (-1568, 129, "limestone_gravel"),
        (-1564, 128, "limestone_gravel"),
        (-1552, 128, "limestone_gravel"),
        (-1551, 127, "veloren_sand"),
        (-1545, 126, "veloren_sand"),
        (-1533, 124, "veloren_sand"),
    ];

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
        let Some(sea) = self.generator.0.config().sea_level else {
            return Err("the shoreline needs a pack with a sea".to_owned());
        };
        let view = self.voxels.view();
        let registry = self.voxels.registry();
        Self::check_transect(sea, |cell| {
            view.block(cell).map(|id| registry.block_of(id).name.path())
        })
    }

    /// Verifies the bed, the entire water column and its exposed surface on both sides of the shore.
    pub(super) fn check_transect<'a>(
        sea: i32,
        block: impl Fn(IVec3) -> Option<&'a str>,
    ) -> Result<(), String> {
        for (x, bed, material) in Self::TRANSECT {
            // Dry columns check one air cell above the bed; wet ones the whole column too.
            for y in bed..=bed.max(sea) + 1 {
                let cell = IVec3::new(x, y, Self::ROW);
                let expected = if y == bed {
                    material
                } else if y <= sea {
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
