//! Classic rendering while shaders are off: the world looks like the classic game, with
//! light levels, facing and corner shading, a painted sky and linear fog in place of every
//! effect.

mod sky;

use bevy::core_pipeline::tonemapping::DebandDither;
use bevy::light::AtmosphereEnvironmentMapLight;
use bevy::pbr::AtmosphereSettings;
use bevy::prelude::*;
use bevy::render::RenderApp;
use bevy::render::extract_component::{
    ExtractComponent, ExtractComponentPlugin,
};

use crate::CameraEnvironment;

/// Marks a world camera rendering classic: it has no atmosphere, the classic sky pass
/// paints its background, and its voxel fog stands in for the underwater passes.
#[derive(Clone, Copy, Component, Debug, Default, ExtractComponent)]
#[extract_app(bevy::render::RenderApp)]
pub struct ClassicView;

/// Carries classic views into the render world and paints their sky.
pub(crate) struct ClassicPlugin;

impl Plugin for ClassicPlugin {
    /// Extracts [`ClassicView`] and registers the classic sky pass.
    fn build(&self, app: &mut App) {
        app.add_plugins(ExtractComponentPlugin::<ClassicView>::default());
        if let Some(render) = app.get_sub_app_mut(RenderApp) {
            sky::ClassicSky::register(render);
        }
    }
}

impl ClassicView {
    /// Moves `camera`, which is classic exactly when `current`, to classic rendering or back
    /// to the physically based sky as `classic` asks. Leaving classic gives the camera its
    /// atmosphere back, from which Bevy rebuilds the sky's lookup tables and light probe, and
    /// its debanding dither, which classic's untone-mapped colors have no use for.
    pub(crate) fn apply(
        classic: bool,
        camera: Entity,
        current: bool,
        commands: &mut Commands<'_, '_>,
    ) {
        if classic == current {
            return;
        }
        let mut entity = commands.entity(camera);
        // Without tone mapping there is nothing to dither.
        if classic {
            entity
                .insert((Self, DebandDither::Disabled))
                .remove::<(AtmosphereSettings, AtmosphereEnvironmentMapLight)>(
                );
        } else {
            entity.remove::<Self>().insert((
                CameraEnvironment::sky_bundle(),
                DebandDither::Enabled,
            ));
        }
        tracing::info!(
            "camera {} now renders {}",
            camera,
            if classic { "classic" } else { "with shaders" }
        );
    }
}
