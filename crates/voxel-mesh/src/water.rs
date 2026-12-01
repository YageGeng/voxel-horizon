//! Non-overlapping water boxes for integrating optical depth against the rendered scene.

use glam::{IVec3, Vec3};
use voxel_block::Aabb;

use crate::LightLevels;

/// Water with uniform incident skylight and block light, in world coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WaterVolume {
    /// Occupied world-space interval.
    pub bounds: Aabb,
    /// Incoming light throughout the interval.
    pub light: LightLevels,
}

impl From<Aabb> for WaterVolume {
    /// A manually supplied optical box defaults to full daylight.
    fn from(bounds: Aabb) -> Self {
        Self {
            bounds,
            light: LightLevels::default(),
        }
    }
}

/// Bounds in sixteenths of a cell so adjacent intervals merge exactly.
struct WaterBox {
    min: IVec3,
    max: IVec3,
    light: LightLevels,
}

impl WaterBox {
    /// Joins adjacent boxes only when the entire common face matches.
    fn extend(&mut self, next: &Self, axis: IVec3) -> bool {
        let cross = IVec3::ONE - axis;
        if self.light != next.light
            || self.max * axis != next.min * axis
            || self.min * cross != next.min * cross
            || self.max * cross != next.max * cross
        {
            return false;
        }
        self.max += (next.max - next.min) * axis;
        true
    }
}

/// The mesher visits x-contiguous rows; coalesce those immediately, then merge rows and layers.
#[derive(Default)]
pub(crate) struct WaterRuns(Vec<WaterBox>);

impl WaterRuns {
    /// Includes exactly the rendered height of the water cell.
    pub(crate) fn push(
        &mut self,
        cell: IVec3,
        height: f32,
        light: LightLevels,
    ) {
        let min = cell * 16;
        let next = WaterBox {
            min,
            light,
            max: min + IVec3::new(16, (height * 16.0) as i32, 16),
        };
        if !self
            .0
            .last_mut()
            .is_some_and(|last| last.extend(&next, IVec3::X))
        {
            self.0.push(next);
        }
    }

    /// Emits disjoint world-space boxes, omitting all air gaps between stacked surfaces.
    pub(crate) fn finish(mut self, origin: Vec3) -> Vec<WaterVolume> {
        self.0.sort_unstable_by_key(|b| {
            (b.min.x, b.max.x, b.min.y, b.max.y, b.min.z)
        });
        self.0.dedup_by(|next, last| last.extend(next, IVec3::Z));
        self.0.sort_unstable_by_key(|b| {
            (b.min.x, b.max.x, b.min.z, b.max.z, b.min.y)
        });
        self.0.dedup_by(|next, last| last.extend(next, IVec3::Y));
        self.0
            .into_iter()
            .map(|b| WaterVolume {
                light: b.light,
                bounds: Aabb {
                    min: origin + b.min.as_vec3() / 16.0,
                    max: origin + b.max.as_vec3() / 16.0,
                },
            })
            .collect()
    }
}
