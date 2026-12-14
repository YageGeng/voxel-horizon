//! Lighting options: light the voxel shaders add beyond Bevy's PBR.

use std::ops::RangeInclusive;

use bevy::prelude::*;
use typed_builder::TypedBuilder;

use super::Choices;
use crate::ScreenSpaceOcclusion;

/// Reflectance model for the main celestial light on opaque voxel surfaces.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq, Reflect)]
#[reflect(Default)]
pub enum TerrainLighting {
    /// Pure cosine response with no view-dependent highlight.
    Lambertian,
    /// Diffuse reflectance with a normalized half-vector highlight.
    #[default]
    BlinnPhong,
    /// Energy-conserving diffuse and specular lobes with a Fresnel term.
    Ashikhmin,
}

impl Choices for TerrainLighting {
    const ALL: &'static [Self] =
        &[Self::Lambertian, Self::BlinnPhong, Self::Ashikhmin];
}

/// Screen-space ambient occlusion in corners and crevices.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq, Reflect)]
#[reflect(Default)]
pub enum Occlusion {
    /// No screen-space occlusion.
    #[default]
    Off,
    /// Four sample pairs per pixel.
    Low,
    /// Twelve sample pairs per pixel over a wider radius.
    High,
}

impl Choices for Occlusion {
    const ALL: &'static [Self] = &[Self::Off, Self::Low, Self::High];
}

impl Occlusion {
    /// Sample pairs per pixel, as Complementary's quality levels take them.
    #[must_use]
    pub const fn iterations(self) -> u32 {
        match self {
            Self::Off => 0,
            Self::Low => 4,
            Self::High => 12,
        }
    }

    /// Sampling radius relative to the screen, before the depth scaling, in thousandths:
    /// about twice this many thousandths of a block reach out on the surface.
    #[must_use]
    pub const fn scale_milli(self) -> u32 {
        match self {
            Self::Off => 0,
            Self::Low => 400,
            Self::High => 600,
        }
    }
}

/// Colored block light flooded through a volume around the eye.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Reflect)]
#[reflect(Default)]
pub enum ColoredLight {
    /// Every block light takes the warm lamp color.
    #[default]
    Off,
    /// 128 blocks across.
    Near,
    /// 256 blocks across.
    Far,
}

impl Choices for ColoredLight {
    const ALL: &'static [Self] = &[Self::Off, Self::Near, Self::Far];
}

impl ColoredLight {
    /// Cells of the volume along world x, y and z; none while off.
    #[must_use]
    pub const fn extent(self) -> Option<UVec3> {
        match self {
            Self::Off => None,
            Self::Near => Some(UVec3::new(128, 64, 128)),
            Self::Far => Some(UVec3::new(256, 128, 256)),
        }
    }
}

/// Light effects of the voxel materials.
#[derive(Clone, Copy, Debug, PartialEq, Reflect, TypedBuilder)]
#[reflect(Default)]
pub struct LightingOptions {
    /// Sun and moon response on terrain and solid buildings.
    #[builder(default)]
    pub terrain: TerrainLighting,
    /// Whether bright texels of emissive textures, such as a torch's flame, glow.
    pub emission: bool,
    /// Whether sky light dims only the ambient light, with sunlight following the shadows
    /// on plants too and a dim cave light; otherwise the cheaper old model, which dims all
    /// of a face's sky and sun light by its sky light, as integrated GPUs need.
    pub ambient: bool,
    /// Screen-space ambient occlusion quality.
    pub occlusion: Occlusion,
    /// Reach of colored block light.
    pub colored_light: ColoredLight,
    /// Whether light sources in the player's hands light their surroundings.
    pub held_light: bool,
    /// Project one cubemap for a held emitter or the nearest colored block source.
    #[builder(default)]
    pub local_shadows: bool,
    /// Scale of the dim light left where no sky light reaches, 1 by default.
    pub cave_brightness: f32,
}

impl Default for LightingOptions {
    /// The low preset's lighting, the cheapest fallback for keys a file leaves out.
    fn default() -> Self {
        super::ShaderProfile::Low.options().lighting
    }
}

impl LightingOptions {
    /// Range of [`Self::cave_brightness`].
    pub const CAVE_BRIGHTNESS: RangeInclusive<f32> = 0.0..=2.0;

    /// Gives `camera` the screen-space occlusion these options ask for, or takes it away.
    /// `current` is what the camera has now; a matching component is left untouched.
    pub(crate) fn apply_camera(
        &self,
        camera: Entity,
        current: Option<&ScreenSpaceOcclusion>,
        commands: &mut Commands<'_, '_>,
    ) {
        let wanted = ScreenSpaceOcclusion::of(self.occlusion);
        if current.copied() == wanted {
            return;
        }
        let mut entity = commands.entity(camera);
        match wanted {
            Some(occlusion) => entity.insert(occlusion),
            None => entity.remove::<ScreenSpaceOcclusion>(),
        };
        tracing::info!("camera {} occlusion now {:?}", camera, self.occlusion);
    }
}
