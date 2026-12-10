//! Post-processing options: anti-aliasing, sharpening, bloom, exposure and color grading.

use std::ops::RangeInclusive;

use bevy::anti_alias::contrast_adaptive_sharpening::ContrastAdaptiveSharpening;
use bevy::anti_alias::smaa::Smaa;
use bevy::anti_alias::taa::TemporalAntiAliasing;
use bevy::core_pipeline::prepass::{
    MotionVectorPrepass, NoBackgroundMotionVectors,
};
use bevy::core_pipeline::tonemapping::Tonemapping;
use bevy::ecs::entity::EntityHashMap;
use bevy::ecs::query::QueryData;
use bevy::post_process::bloom::Bloom;
use bevy::prelude::*;
use bevy::render::camera::{MipBias, TemporalJitter};
use bevy::render::view::ColorGrading;
use typed_builder::TypedBuilder;

use super::Choices;

/// How edges are smoothed.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Reflect)]
#[reflect(Default)]
pub enum AntiAliasing {
    /// Native pixels.
    #[default]
    Off,
    /// Morphological post-process anti-aliasing.
    Smaa,
    /// Four geometry samples per pixel.
    Msaa4,
    /// Temporal anti-aliasing; needs motion vectors.
    Taa,
}

impl Choices for AntiAliasing {
    const ALL: &'static [Self] =
        &[Self::Off, Self::Smaa, Self::Msaa4, Self::Taa];
}

impl AntiAliasing {
    /// Whether this is temporal anti-aliasing, which needs motion vectors.
    #[must_use]
    pub const fn is_temporal(self) -> bool {
        matches!(self, Self::Taa)
    }

    /// The camera's sample count: only MSAA multisamples.
    #[must_use]
    pub const fn msaa(self) -> Msaa {
        match self {
            Self::Msaa4 => Msaa::Sample4,
            Self::Off | Self::Smaa | Self::Taa => Msaa::Off,
        }
    }
}

/// The curve that maps scene light to display color.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Reflect)]
#[reflect(Default)]
pub enum ToneMapper {
    /// ACES fitted; the night ambient light was tuned against it.
    #[default]
    Aces,
    /// AgX.
    AgX,
    /// Tony McMapface.
    TonyMcMapface,
}

impl Choices for ToneMapper {
    const ALL: &'static [Self] = &[Self::Aces, Self::AgX, Self::TonyMcMapface];
}

impl From<ToneMapper> for Tonemapping {
    /// Bevy's tone mapping for each choice.
    fn from(mapper: ToneMapper) -> Self {
        match mapper {
            ToneMapper::Aces => Self::AcesFitted,
            ToneMapper::AgX => Self::AgX,
            ToneMapper::TonyMcMapface => Self::TonyMcMapface,
        }
    }
}

/// Post-processing parameters of the world camera.
#[derive(Clone, Copy, Debug, PartialEq, Reflect, TypedBuilder)]
#[reflect(Default)]
pub struct PostOptions {
    /// Edge smoothing.
    pub anti_aliasing: AntiAliasing,
    /// Contrast-adaptive sharpening strength, 0 to 1; 0 removes the pass.
    pub sharpening: f32,
    /// Bloom strength, 0 to 1; 0 removes the pass and 0.5 is Bevy's natural bloom.
    pub bloom: f32,
    /// Whether exposure follows the light around the eye.
    pub eye_adaptation: bool,
    /// Exposure offset in EV; positive brightens.
    pub exposure_compensation: f32,
    /// Tone mapping curve.
    pub tone_mapper: ToneMapper,
    /// Saturation after tone mapping; 1 keeps colors as they are.
    pub saturation: f32,
    /// Share of the target's resolution the world renders at before it is scaled up.
    pub render_scale: f32,
}

impl Default for PostOptions {
    /// The low preset's post-processing, the cheapest fallback for keys a file leaves out.
    fn default() -> Self {
        super::ShaderProfile::Low.options().post
    }
}

/// The camera components post-processing options control.
#[derive(QueryData)]
#[query_data(mutable)]
pub(crate) struct PostView {
    pub(crate) entity: Entity,
    msaa: &'static mut Msaa,
    tonemapping: &'static mut Tonemapping,
    grading: &'static mut ColorGrading,
    bloom: Option<&'static mut Bloom>,
    sharpening: Option<&'static mut ContrastAdaptiveSharpening>,
    taa: Has<TemporalAntiAliasing>,
    smaa: Has<Smaa>,
}

impl PostOptions {
    /// Sharpening strength range.
    pub const SHARPENING: RangeInclusive<f32> = 0.0..=1.0;
    /// Bloom strength range.
    pub const BLOOM: RangeInclusive<f32> = 0.0..=1.0;
    /// Exposure compensation range in EV.
    pub const EXPOSURE_COMPENSATION: RangeInclusive<f32> = -2.0..=2.0;
    /// Saturation range.
    pub const SATURATION: RangeInclusive<f32> = 0.5..=1.5;
    /// Render scale range.
    pub const RENDER_SCALE: RangeInclusive<f32> = 0.5..=1.0;
    /// Bloom intensity at full strength: twice Bevy's natural bloom.
    const FULL_BLOOM: f32 = 0.30;

    /// Moves one camera to these options, without tone mapping while it renders `classic`.
    /// Values are written only when they differ and components are inserted or removed only
    /// when their presence changes, so unchanged options never re-specialize pipelines.
    pub(crate) fn apply(
        &self,
        view: PostViewItem<'_, '_>,
        classic: bool,
        commands: &mut Commands<'_, '_>,
    ) {
        let PostViewItem {
            entity,
            mut msaa,
            mut tonemapping,
            mut grading,
            bloom,
            sharpening,
            taa,
            smaa,
        } = view;
        let mut camera = commands.entity(entity);
        msaa.set_if_neq(self.anti_aliasing.msaa());
        let wants_taa = self.anti_aliasing.is_temporal();
        if wants_taa != taa {
            if wants_taa {
                // Requires the motion vector prepass, jitter and mip bias; a fresh component
                // starts with an empty history.
                camera.insert((
                    TemporalAntiAliasing::default(),
                    NoBackgroundMotionVectors,
                ));
            } else {
                camera.remove::<(
                    TemporalAntiAliasing,
                    MotionVectorPrepass,
                    TemporalJitter,
                    MipBias,
                    NoBackgroundMotionVectors,
                )>();
            }
        }
        let wants_smaa = self.anti_aliasing == AntiAliasing::Smaa;
        if wants_smaa != smaa {
            if wants_smaa {
                camera.insert(Smaa::default());
            } else {
                camera.remove::<Smaa>();
            }
        }
        if wants_taa != taa || wants_smaa != smaa {
            tracing::info!(
                "camera {} anti-aliasing now {:?}",
                entity,
                self.anti_aliasing
            );
        }
        // The classic game shows its colors as they are.
        tonemapping.set_if_neq(if classic {
            Tonemapping::None
        } else {
            self.tone_mapper.into()
        });
        if (grading.global.post_saturation - self.saturation).abs()
            > f32::EPSILON
        {
            grading.global.post_saturation = self.saturation;
        }
        let intensity = Self::FULL_BLOOM * self.bloom;
        match bloom {
            _ if self.bloom <= 0.0 => {
                camera.remove::<Bloom>();
            },
            Some(mut bloom) => {
                if (bloom.intensity - intensity).abs() > f32::EPSILON {
                    bloom.intensity = intensity;
                }
            },
            None => {
                camera.insert(Bloom {
                    intensity,
                    ..Bloom::NATURAL
                });
            },
        }
        match sharpening {
            // Below native resolution the present camera sharpens after scaling up instead.
            _ if self.sharpening <= 0.0 || self.render_scale < 1.0 => {
                camera.remove::<ContrastAdaptiveSharpening>();
            },
            Some(mut cas) => {
                if (cas.sharpening_strength - self.sharpening).abs()
                    > f32::EPSILON
                {
                    cas.sharpening_strength = self.sharpening;
                }
            },
            None => {
                camera.insert(ContrastAdaptiveSharpening {
                    enabled: true,
                    sharpening_strength: self.sharpening,
                    denoise: false,
                });
            },
        }
    }
}

/// Whether each camera was active when last seen, to catch cameras switched back on.
#[derive(Default)]
pub(crate) struct ActiveCameras(EntityHashMap<bool>);

impl ActiveCameras {
    /// Starts a fresh temporal history on cameras that become active again. Cameras of the
    /// same size share history textures, so a returning camera would otherwise blend in the
    /// frames the other camera rendered meanwhile.
    pub(crate) fn reset_taa_history(
        mut cameras: Query<
            '_,
            '_,
            (Entity, &Camera, &mut TemporalAntiAliasing),
            Changed<Camera>,
        >,
        mut active: Local<'_, Self>,
    ) {
        for (entity, camera, mut taa) in &mut cameras {
            let was_active = active.0.insert(entity, camera.is_active);
            if camera.is_active && was_active == Some(false) {
                taa.reset = true;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A camera that becomes active again starts a fresh TAA history instead of blending in
    /// frames another camera left in the shared history textures.
    #[test]
    fn reactivated_cameras_reset_taa_history() {
        let mut app = App::new();
        app.add_systems(Update, ActiveCameras::reset_taa_history);
        let camera = |app: &mut App, active: bool| {
            app.world_mut()
                .spawn((
                    Camera {
                        is_active: active,
                        ..default()
                    },
                    TemporalAntiAliasing::default(),
                ))
                .id()
        };
        let player = camera(&mut app, true);
        let spectator = camera(&mut app, false);
        app.update();
        // Rendering clears the flag after the first frame of each history.
        for entity in [player, spectator] {
            app.world_mut()
                .get_mut::<TemporalAntiAliasing>(entity)
                .unwrap()
                .reset = false;
        }
        let activate = |app: &mut App, entity: Entity, active: bool| {
            app.world_mut().get_mut::<Camera>(entity).unwrap().is_active =
                active;
        };
        activate(&mut app, player, false);
        activate(&mut app, spectator, true);
        app.update();
        let reset = |app: &App, entity: Entity| {
            app.world()
                .get::<TemporalAntiAliasing>(entity)
                .unwrap()
                .reset
        };
        assert!(reset(&app, spectator));
        assert!(!reset(&app, player));
        app.world_mut()
            .get_mut::<TemporalAntiAliasing>(spectator)
            .unwrap()
            .reset = false;
        activate(&mut app, spectator, false);
        activate(&mut app, player, true);
        app.update();
        assert!(reset(&app, player));
        assert!(!reset(&app, spectator));
    }
}
