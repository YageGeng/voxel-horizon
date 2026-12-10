//! The fog parameters `voxel_fog.wesl` reads, grouped by layer.

use bevy::prelude::*;
use typed_builder::TypedBuilder;

/// One exponential height layer of fog: densest at and below `floor`, thinning by a factor
/// of e every `height` blocks above it.
#[derive(Clone, Copy, Debug, PartialEq, Reflect)]
pub struct HeightLayer {
    /// Extinction per block at and below the floor.
    pub density: f32,
    /// Height below which the layer is densest.
    pub floor: f32,
    /// Rise, in blocks, over which the layer thins by a factor of e.
    pub height: f32,
}

impl HeightLayer {
    /// No fog at all: the mist outside its times and worlds.
    pub const NONE: Self = Self {
        density: 0.,
        floor: 0.,
        height: 1.,
    };

    /// The distant haze, as tuned in the fog and atmosphere step: about 16% at 150 blocks
    /// near its floor.
    pub const HAZE: Self = Self {
        density: 0.0012,
        floor: 63.,
        height: 48.,
    };

    /// Morning and night mist over a world whose sea lies at `sea_level`: dense and shallow,
    /// so it settles in valleys and over water just above the sea.
    #[must_use]
    pub fn mist(sea_level: f32) -> Self {
        Self {
            density: 0.02,
            floor: sea_level + 4.,
            height: 10.,
        }
    }

    /// This layer with its density multiplied by `factor`.
    #[must_use]
    pub fn scaled(self, factor: f32) -> Self {
        Self {
            density: self.density * factor,
            ..self
        }
    }
}

/// Horizontal distances, in blocks, over which terrain fades into the sky before the edge
/// of the loaded world.
#[derive(Clone, Copy, Debug, PartialEq, Reflect)]
pub struct BorderFog {
    /// Where terrain starts fading.
    pub start: f32,
    /// Where terrain has fully faded; keep it inside the loaded terrain.
    pub end: f32,
}

impl Default for BorderFog {
    /// No fade at any distance.
    fn default() -> Self {
        Self {
            start: f32::MAX,
            end: f32::MAX,
        }
    }
}

/// Everything `apply_fog` and the light shafts read of the fog, as the shared fog buffer
/// holds it.
/// The haze and border fog take their color from the view's atmosphere environment map, so
/// views without one stay clear of them.
#[derive(Clone, Copy, Debug, PartialEq, Reflect, TypedBuilder)]
pub struct TerrainFog {
    /// Border fade before the edge of the loaded world.
    #[builder(default)]
    pub border: BorderFog,
    /// Distant haze.
    #[builder(default = HeightLayer::HAZE)]
    pub haze: HeightLayer,
    /// Morning and night mist; zero density outside the times and worlds that have it.
    #[builder(default = HeightLayer::NONE)]
    pub mist: HeightLayer,
    /// How deep in an enclosed cave the active world camera is, 0 to 1.
    #[builder(default)]
    pub cave: f32,
    /// 1 while the active world camera's eye is under water, else 0; classic rendering
    /// fogs the view blue then.
    #[builder(default)]
    pub underwater: f32,
}

impl Default for TerrainFog {
    /// Haze only: no border fade, mist or cave fog.
    fn default() -> Self {
        Self::builder().build()
    }
}

impl From<TerrainFog> for Vec<f32> {
    /// The fields in the order `fog_layers.wesl` declares them.
    fn from(fog: TerrainFog) -> Self {
        let TerrainFog {
            border,
            haze,
            mist,
            cave,
            underwater,
        } = fog;
        vec![
            border.start,
            border.end,
            haze.density,
            haze.floor,
            haze.height,
            mist.density,
            mist.floor,
            mist.height,
            cave,
            underwater,
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The fog flattens into the order `voxel_fog.wesl` declares its fields in.
    #[test]
    fn terrain_fog_flattens_in_shader_order() {
        let fog = TerrainFog::builder()
            .border(BorderFog { start: 1., end: 2. })
            .haze(HeightLayer {
                density: 3.,
                floor: 4.,
                height: 5.,
            })
            .mist(HeightLayer {
                density: 6.,
                floor: 7.,
                height: 8.,
            })
            .cave(9.)
            .underwater(10.)
            .build();
        assert_eq!(
            Vec::<f32>::from(fog),
            [1., 2., 3., 4., 5., 6., 7., 8., 9., 10.]
        );
    }

    /// Scenes that never compose a fog keep today's haze and no mist or cave fog.
    #[test]
    fn default_fog_has_no_mist_or_cave() {
        let fog = TerrainFog::default();
        assert_eq!(fog.haze, HeightLayer::HAZE);
        assert_eq!(fog.mist, HeightLayer::NONE);
        assert_eq!(fog.cave, 0.);
    }
}
