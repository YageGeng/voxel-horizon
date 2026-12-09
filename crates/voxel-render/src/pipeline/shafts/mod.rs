//! Light shafts: sunlight the haze and mist scatter toward the eye wherever the sun's shadow
//! leaves the air lit, marched at half resolution and composited before temporal
//! anti-aliasing, like the volumetric light of Iris shader packs' composite passes.

mod pipeline;

use bevy::prelude::*;
use bevy::render::RenderApp;
use bevy::render::extract_component::ExtractComponent;

pub(crate) use pipeline::ShaftsPipeline;

/// Marches light shafts for this world camera with `steps` samples per half-resolution
/// pixel; shader options insert it while shafts are on.
#[derive(Clone, Component, Copy, Debug, Eq, ExtractComponent, PartialEq)]
#[extract_app(RenderApp)]
pub struct LightShafts {
    /// Shadow samples along each pixel's ray.
    pub steps: u32,
}
