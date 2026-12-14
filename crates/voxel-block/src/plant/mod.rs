//! Plant pose and picking belong to the shared registry. Servers never open
//! a texture, and client mesh workers make precisely the same pose choice.

pub mod layout;

use glam::{IVec3, Vec3};

use crate::{
    Aabb, BlockRegistry, BlockState, PlantModel, PlantVariants, RegistryError,
};

/// Static extent outside the root cell. Only the artist's voxel grid affects
/// interaction. Wind and the camera's level of detail are presentation effects.
pub const OVERHANG: Vec3 = Vec3::new(
    (layout::SIDE as f32 / layout::UNITS - 1.) * 0.5,
    layout::HEIGHT as f32 / layout::UNITS - 1.,
    (layout::SIDE as f32 / layout::UNITS - 1.) * 0.5,
);
const _: () = assert!(layout::SIDE <= 15 && layout::HEIGHT <= 15);

/// One coordinate-stable choice, including an independent rank for LOD transitions.
#[derive(Clone, Copy, Debug)]
pub struct PlantPose {
    pub row: u16,
    pub turn: u8,
    pub rank: u8,
}

impl PlantModel {
    /// Look below only for species with both a bare and a snow-covered form.
    #[must_use]
    pub fn variants(self, on_snow: impl FnOnce() -> bool) -> PlantVariants {
        self.snow.filter(|_| on_snow()).unwrap_or(self.normal)
    }
}

impl PlantVariants {
    /// The end is exclusive and widened before adding a potentially untrusted count.
    #[must_use]
    pub fn rows(self) -> std::ops::Range<usize> {
        let first = usize::from(self.first);
        first..first + usize::from(self.count.get())
    }

    /// Use absolute coordinates across negative chunk seams. Keep the low
    /// quarter-turn bits separate from the specimen choice.
    #[must_use]
    pub fn pose(self, world: IVec3) -> PlantPose {
        let mut bits = u64::from(world.x.cast_unsigned())
            | (u64::from(world.z.cast_unsigned()) << 32);
        bits = (bits ^ (bits >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        bits = (bits ^ (bits >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        bits ^= bits >> 31;
        let index = (bits >> 2) % u64::from(self.count.get());
        PlantPose {
            row: self.first + index as u16,
            turn: (bits & 3) as u8,
            rank: (bits >> 56) as u8,
        }
    }
}

/// Half-open model bounds and their four unbent world orientations.
#[derive(Clone, Debug)]
pub struct Shape {
    cells: [u8; 6],
    turns: [Aabb; 4],
}

impl TryFrom<(usize, &[u8; 6])> for Shape {
    type Error = RegistryError;

    /// Rotate about the center of the root cell using the shader's XZ axes.
    fn try_from((row, &cells): (usize, &[u8; 6])) -> Result<Self, Self::Error> {
        let [x, y, z, max_x, max_y, max_z] = cells.map(f32::from);
        let width = layout::SIDE as f32;
        if x >= max_x
            || z >= max_z
            || y >= max_y
            || max_x > width
            || max_z > width
            || max_y > layout::HEIGHT as f32
        {
            return Err(RegistryError::BadPlantBounds { row, cells });
        }
        let offset = Vec3::new(1., 0., 1.) * OVERHANG;
        let mut bounds = Aabb {
            min: Vec3::new(x, y, z) / layout::UNITS - offset,
            max: Vec3::new(max_x, max_y, max_z) / layout::UNITS - offset,
        };
        let turns = std::array::from_fn(|_| {
            let current = bounds;
            let Aabb { min, max } = current;
            bounds = Aabb {
                min: Vec3::new(1. - max.z, min.y, min.x),
                max: Vec3::new(1. - min.z, max.y, max.x),
            };
            current
        });
        Ok(Self { cells, turns })
    }
}

impl PlantVariants {
    /// Compute the static selection envelope while validating a whole range,
    /// including models that will only be used after a snowfall.
    pub(crate) fn envelope(
        self,
        shapes: &[Shape],
    ) -> Result<Aabb, std::ops::Range<usize>> {
        shapes
            .get(self.rows())
            .into_iter()
            .flatten()
            .flat_map(|shape| shape.turns)
            .reduce(|a, b| a.union(&b))
            .ok_or_else(|| self.rows())
    }
}

impl BlockRegistry {
    /// Geometry in atlas order, used to verify the selected pack's GPU resource.
    pub fn plant_shapes(&self) -> impl ExactSizeIterator<Item = [u8; 6]> + '_ {
        self.plant_shapes.iter().map(|shape| shape.cells)
    }

    /// Resolve the same pose as the mesher without allocating any boxes.
    #[must_use]
    pub fn selection_at<'a>(
        &'a self,
        state: &'a BlockState,
        cell: IVec3,
        on_snow: impl FnOnce() -> bool,
    ) -> &'a [Aabb] {
        if let Some(model) = state.plant
            && !state.selection.is_empty()
        {
            let pose = model.variants(on_snow).pose(cell);
            if let Some(shape) = self.plant_shapes.get(usize::from(pose.row))
                && let Some(bounds) = shape.turns.get(usize::from(pose.turn))
            {
                return std::slice::from_ref(bounds);
            }
        }
        &state.selection
    }
}
