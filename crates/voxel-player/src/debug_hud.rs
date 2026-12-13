//! On-demand streaming and real frame-time overlay.

use crate::{LocalPlayer, PhysicsPos};
use bevy::prelude::*;
use std::time::Duration;
use voxel_chunk::ChunkPos;
use voxel_scene::{SectionCensus, StreamingQueues};
use voxel_ui::theme::{DEBUG_SURFACE, TEXT_ON_DARK, TOAST_EDGE};
use voxel_world::ChunkMap;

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
            DespawnOnExit(voxel_state::GameState::InGame),
        ));
    }

    /// Samples the player's biome and streaming queues at most four times per second after first display.
    pub(crate) fn refresh(
        hud: Single<'_, '_, (&mut Self, &mut Text)>,
        time: Res<'_, Time<Real>>,
        player: Query<'_, '_, &PhysicsPos, With<LocalPlayer>>,
        map: Res<'_, ChunkMap>,
        queues: StreamingQueues<'_, '_>,
        mut census: Option<ResMut<'_, SectionCensus>>,
    ) {
        let (mut hud, mut text) = hud.into_inner();
        hud.frames += 1;
        hud.elapsed += time.delta();
        if !text.is_empty() && hud.elapsed < Duration::from_millis(250) {
            return;
        }
        let Ok(player) = player.single() else {
            return;
        };
        let feet = player.curr.floor().as_ivec3();
        let (chunk, _) = ChunkPos::from_world(feet);
        // A remote F3 overlay must not generate new regions just for diagnostics.
        let biome = map
            .0
            .biome(feet.x, feet.z)
            .map_or_else(|| "—".to_owned(), |value| format!("{value:?}"));
        let IVec3 { x, y, z } = chunk.0;
        let ms = hud.elapsed.as_secs_f64() * 1000. / f64::from(hud.frames);
        let loaded = queues.loaded();
        let (generation, generating) = queues.generation();
        let (mesh, meshing) = queues.mesh();
        // The census records one main-view sample, then waits for the next refresh to re-arm it.
        let terrain = census.as_deref_mut().filter(|c| c.sampled).map_or_else(
            String::new,
            |census| {
                let [frustum, drawn] = census.triangles;
                let [_, sections] = census.sections;
                *census = SectionCensus::default();
                format!(
                    "\nTerrain  {drawn} tris drawn ({frustum} in frustum), {sections} chunks"
                )
            },
        );
        text.set_if_neq(Text(format!(
            "Frame  {ms:.1} ms\nPlayer chunk  {x}, {y}, {z}\nBiome  {biome}\nChunks loaded  {loaded}\nGeneration  {generation} queued, {generating} running\nMesh  {mesh} queued, {meshing} running{terrain}"
        )));
        *hud = Self::default();
    }
}
