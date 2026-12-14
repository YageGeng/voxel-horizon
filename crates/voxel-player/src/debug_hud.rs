//! On-demand streaming and real frame-time overlay.

use crate::{LocalPlayer, PhysicsPos};
use bevy::{ecs::system::SystemParam, prelude::*};
use std::{
    fmt::{self, Write},
    time::Duration,
};
use voxel_assets::Translations;
use voxel_chunk::{Biome, ChunkPos};
use voxel_core::{DayTime, WeatherKind};
use voxel_render::WeatherFrame;
use voxel_scene::{HorizonCoverage, SectionCensus, StreamingQueues};
use voxel_ui::{
    GameSettings,
    theme::{DEBUG_SURFACE, TEXT_ON_DARK, TOAST_EDGE},
};
use voxel_world::ChunkMap;

/// Read published resources only. Opening the panel must not trigger
/// terrain generation, load any weather cells or add render work.
#[derive(SystemParam, typed_builder::TypedBuilder)]
pub(crate) struct EnvironmentDetails<'w> {
    map: Res<'w, ChunkMap>,
    translations: Res<'w, Translations>,
    settings: Res<'w, GameSettings>,
    #[builder(default)]
    day: Option<Res<'w, DayTime>>,
    #[builder(default)]
    weather: Option<Res<'w, WeatherFrame>>,
    #[builder(default)]
    horizon: Option<Res<'w, HorizonCoverage>>,
}

/// Format one refresh in a single buffer using the same %s placeholders as the menus.
struct DebugText<'a> {
    translations: &'a Translations,
    locale: &'a str,
    buffer: String,
}

impl<'a> DebugText<'a> {
    /// Resolve the selected locale and keep the pack's normal English fallback.
    fn label(&self, key: &'static str) -> &'a str {
        self.translations.text(self.locale, key)
    }

    /// Write positional values directly into the translated row.
    fn line(&mut self, key: &'static str, values: &[&dyn fmt::Display]) {
        if !self.buffer.is_empty() {
            self.buffer.push('\n');
        }
        let mut parts = self.label(key).split("%s");
        self.buffer.push_str(parts.next().unwrap_or_default());
        for (value, part) in values.iter().zip(parts) {
            write!(self.buffer, "{value}{part}").expect("writing to a string");
        }
    }

    /// Map every wire classification explicitly so a new biome needs a localized name.
    fn biome(&self, biome: Biome) -> &'a str {
        self.label(match biome {
            Biome::Plains => "biome.horizon.plains",
            Biome::Forest => "biome.horizon.forest",
            Biome::Desert => "biome.horizon.desert",
            Biome::Snowy => "biome.horizon.snowy",
            Biome::IceCap => "biome.horizon.ice_cap",
            Biome::Taiga => "biome.horizon.taiga",
            Biome::Tundra => "biome.horizon.tundra",
            Biome::MixedForest => "biome.horizon.mixed_forest",
            Biome::Meadow => "biome.horizon.meadow",
            Biome::Rainforest => "biome.horizon.rainforest",
            Biome::Savanna => "biome.horizon.savanna",
            Biome::Badlands => "biome.horizon.badlands",
            Biome::RedCanyon => "biome.horizon.red_canyon",
            Biome::Swamp => "biome.horizon.swamp",
            Biome::Wetland => "biome.horizon.wetland",
            Biome::RiverValley => "biome.horizon.river_valley",
            Biome::Lake => "biome.horizon.lake",
            Biome::ShallowOcean => "biome.horizon.shallow_ocean",
            Biome::DeepOcean => "biome.horizon.deep_ocean",
            Biome::CoralReef => "biome.horizon.coral_reef",
            Biome::Beach => "biome.horizon.beach",
            Biome::AlpineMeadow => "biome.horizon.alpine_meadow",
            Biome::RockyMountain => "biome.horizon.rocky_mountain",
            Biome::Glacier => "biome.horizon.glacier",
        })
    }
}

impl EnvironmentDetails<'_> {
    /// Show the forecast separately from local shelter and use the precipitation
    /// phase seen by the camera when a wet air mass crosses a snowy biome.
    fn describe(&self, text: &mut DebugText<'_>) {
        if let Some(clock) = &self.day {
            let minutes = clock.ticks % DayTime::DAY * 1440 / DayTime::DAY;
            text.line(
                "debug.time",
                &[
                    &(clock.ticks / DayTime::DAY + 1),
                    &format_args!("{:02}:{:02}", minutes / 60, minutes % 60),
                    &clock.ticks,
                    &DayTime::TPS,
                ],
            );
        }
        if let Some(frame) = &self.weather {
            let air = frame.air;
            let kind = text.label(match air.kind() {
                WeatherKind::Clear => "weather.horizon.clear",
                WeatherKind::Cloudy => "weather.horizon.cloudy",
                WeatherKind::Rain if frame.snowy => "weather.horizon.snow",
                WeatherKind::Rain => "weather.horizon.rain",
                WeatherKind::Storm => "weather.horizon.storm",
            });
            let phase = text.label(if frame.snowy {
                "debug.snow"
            } else {
                "debug.rain"
            });
            let shelter = text.label(if frame.exposed {
                "debug.open"
            } else {
                "debug.sheltered"
            });
            text.line(
                "debug.weather",
                &[
                    &kind,
                    &format_args!("{:.0}", air.cloud * 100.),
                    &phase,
                    &format_args!("{:.0}", air.rain * 100.),
                    &shelter,
                ],
            );
            text.line(
                "debug.wind",
                &[
                    &format_args!("{:+.1}", air.wind.x),
                    &format_args!("{:+.1}", air.wind.y),
                ],
            );
        }
        if let Some(coverage) = &self.horizon {
            text.line(
                "debug.horizon",
                &[&format_args!("{:.0}", coverage.distance), &coverage.pending],
            );
        }
    }
}

/// Owns the wall-time samples accumulated since the last visible refresh.
#[derive(Component, Default)]
pub(crate) struct DebugHud {
    elapsed: Duration,
    frames: u32,
}

impl DebugHud {
    /// Creates the label on the first F3 press and releases it on the next.
    pub(crate) fn toggle(
        mut commands: Commands<'_, '_>,
        hud: Query<'_, '_, Entity, With<Self>>,
    ) {
        if let Ok(entity) = hud.single() {
            commands.entity(entity).despawn();
            // Stop the per-refresh terrain census along with the panel.
            commands.remove_resource::<SectionCensus>();
            return;
        }
        // Reset rather than init: a census left by a despawn on state exit may hold a stale sample.
        commands.insert_resource(SectionCensus::default());
        commands.spawn((
            Self::default(),
            Text::default(),
            TextFont::from_font_size(14.),
            TextColor(TEXT_ON_DARK),
            BackgroundColor(DEBUG_SURFACE),
            BorderColor::all(TOAST_EDGE.with_alpha(0.12)),
            Node {
                position_type: PositionType::Absolute,
                left: px(12),
                top: px(12),
                padding: UiRect::axes(px(12), px(8)),
                border: UiRect::all(px(1)),
                border_radius: BorderRadius::all(px(6)),
                ..default()
            },
            DespawnOnExit(voxel_core::GameState::InGame),
        ));
    }

    /// Sample counters at 4 Hz and relabel an open panel immediately on a language change.
    pub(crate) fn refresh(
        hud: Single<'_, '_, (&mut Self, &mut Text)>,
        time: Res<'_, Time<Real>>,
        player: Query<'_, '_, &PhysicsPos, With<LocalPlayer>>,
        queues: StreamingQueues<'_, '_>,
        environment: EnvironmentDetails<'_>,
        mut census: Option<ResMut<'_, SectionCensus>>,
    ) {
        let (mut hud, mut text) = hud.into_inner();
        hud.frames += 1;
        hud.elapsed += time.delta();
        if !text.is_empty()
            && hud.elapsed < Duration::from_millis(250)
            && !environment.settings.is_changed()
            && !environment.translations.is_changed()
        {
            return;
        }
        let Ok(player) = player.single() else {
            return;
        };
        let feet = player.curr.floor().as_ivec3();
        let (chunk, _) = ChunkPos::from_world(feet);
        // A remote F3 overlay must not generate new regions just for diagnostics.
        let mut panel = DebugText {
            translations: &environment.translations,
            locale: environment.settings.locale(&environment.translations),
            buffer: String::with_capacity(text.len().max(384)),
        };
        let biome = environment
            .map
            .0
            .biome(feet.x, feet.z)
            .map_or("—", |value| panel.biome(value));
        let IVec3 { x, y, z } = chunk.0;
        let ms = hud.elapsed.as_secs_f64() * 1000. / f64::from(hud.frames);
        panel.line("debug.frame", &[&format_args!("{ms:.1}")]);
        panel.line("debug.player_chunk", &[&x, &y, &z]);
        panel.line("debug.biome", &[&biome]);
        environment.describe(&mut panel);
        let (generation, generating) = queues.generation();
        let (mesh, meshing) = queues.mesh();
        panel.line("debug.loaded", &[&queues.loaded()]);
        panel.line("debug.generation", &[&generation, &generating]);
        panel.line("debug.mesh", &[&mesh, &meshing]);
        // The census records one main-view sample, then waits for the next refresh to re-arm it.
        if let Some(census) = census.as_deref_mut().filter(|c| c.sampled) {
            let [frustum, drawn] = census.triangles;
            let [_, sections] = census.sections;
            panel.line("debug.terrain", &[&drawn, &frustum, &sections]);
            *census = SectionCensus::default();
        }
        text.set_if_neq(Text(panel.buffer));
        *hud = Self::default();
    }
}
