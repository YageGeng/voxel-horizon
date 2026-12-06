//! Spawning the player and cameras.

mod chest;

pub(crate) use chest::StarterChest;

use std::collections::HashMap;

use bevy::camera_controller::free_camera::{FreeCamera, FreeCameraState};
use bevy::prelude::*;
use voxel_assets::{Blocks, GameState};
use voxel_block::{BlockId, BlockRegistry, ViewMedium};
use voxel_chunk::{Chunk, ChunkPos};
use voxel_render::{CameraEnvironment, TerrainQuality};
use voxel_world::{Generator, StreamingAnchor};
use voxel_worldgen::TerrainGenerator;

use crate::save::SavedPlayer;
use crate::{PhysicsPos, Player, PlayerCamera, SpectatorCamera};

/// Chosen once at world entry; the streaming camera and all starter sites use this same cell.
#[derive(Resource)]
pub(crate) struct SpawnSite(pub(crate) IVec3);

/// Reuses generated neighboring chunks while testing candidates against their actual geometry.
struct SpawnSearch<'a> {
    terrain: &'a TerrainGenerator,
    blocks: &'a BlockRegistry,
    chunks: HashMap<ChunkPos, Chunk>,
}

impl SpawnSearch<'_> {
    /// Returns the final state, including trees crossing horizontal and vertical chunk boundaries.
    fn block(&mut self, cell: IVec3) -> BlockId {
        let (pos, local) = ChunkPos::from_world(cell);
        self.chunks
            .entry(pos)
            .or_insert_with(|| self.terrain.generate(pos))
            .get(local)
    }

    /// Confirms a dry supporting face underneath the player's unobstructed collision volume.
    fn dry_site(&mut self, x: i32, z: i32) -> Option<IVec3> {
        let surface = self.terrain.surface_at(x, z);
        let feet = IVec3::new(x, surface.ground + 1, z);
        if surface.water.is_some_and(|(_, level)| level >= feet.y) {
            return None;
        }
        let curr = feet.as_vec3() + Vec3::new(0.5, 0., 0.5);
        let body = PhysicsPos { prev: curr, curr }.body();
        let below = feet - IVec3::Y;
        let support = self.block(below);
        // Probe just below the feet, using the same baked boxes as the physics sweep.
        let probe = body.translated(-0.01 * Vec3::Y);
        let state = self.blocks.state(support);
        if self.blocks.block_of(support).view_medium != ViewMedium::Air
            || !state.solid
            || !state.collision.iter().any(|shape| {
                probe.intersects(&shape.translated(below.as_vec3()))
            })
        {
            return None;
        }
        for cell in body.collision_cells() {
            let block = self.block(cell);
            if self.blocks.block_of(block).view_medium != ViewMedium::Air
                || self.blocks.state(block).collision.iter().any(|shape| {
                    body.intersects(&shape.translated(cell.as_vec3()))
                })
            {
                return None;
            }
        }
        Some(feet)
    }

    /// Checks Manhattan-distance rings, resolving equal distances by X and then Z.
    fn select(&mut self) -> IVec3 {
        const RADIUS: i32 = 64;
        for radius in 0..=RADIUS {
            for x in -radius..=radius {
                let z = radius - x.abs();
                if let Some(site) = self.dry_site(x, -z) {
                    return site;
                }
                if z != 0
                    && let Some(site) = self.dry_site(x, z)
                {
                    return site;
                }
            }
        }
        let surface = self.terrain.surface_at(0, 0);
        let height = surface
            .water
            .map_or(surface.ground, |(_, level)| surface.ground.max(level));
        // Even a pack requesting water above the world can only fill through the last valid cell.
        let feet_y =
            height.saturating_add(1).min(ChunkPos::MAX_Y * Chunk::SIZE);
        tracing::warn!(
            "no supported dry spawn within {RADIUS} blocks of the origin for seed {}; spawning above the origin at y={}",
            self.terrain.config().seed,
            feet_y
        );
        IVec3::new(0, feet_y, 0)
    }
}

impl SpawnSite {
    /// Resolves the spawn against generated chunks before either player or chest placement.
    pub(crate) fn prepare(
        mut commands: Commands<'_, '_>,
        generator: Res<'_, Generator>,
        blocks: Res<'_, Blocks>,
    ) {
        let site = SpawnSearch {
            terrain: &generator.0,
            blocks: &blocks.0,
            chunks: HashMap::new(),
        }
        .select();
        tracing::info!(
            "selected spawn cell {} for seed {}",
            site,
            generator.0.config().seed
        );
        commands.insert_resource(Self(site));
    }
}

impl Player {
    /// Free-camera state that ignores input: the controller reacts even on
    /// an inactive camera, so it stays off until F4 hands it control.
    fn disabled_controller() -> FreeCameraState {
        let mut state = FreeCameraState::default();
        state.enabled = false;
        state
    }

    /// Spawns the player at the selected world-entry site, or where a saved player left,
    /// with its first-person camera and an inactive spectator camera.
    pub(crate) fn spawn(
        mut commands: Commands<'_, '_>,
        site: Res<'_, SpawnSite>,
        saved: Option<Res<'_, SavedPlayer>>,
        quality: Option<Res<'_, TerrainQuality>>,
    ) {
        let msaa = quality.as_deref().copied().unwrap_or_default().msaa();
        let feet = saved.as_deref().map_or_else(
            || site.0.as_vec3() + Vec3::new(0.5, 0., 0.5),
            SavedPlayer::position,
        );
        let (look, velocity) = saved
            .as_deref()
            .map(SavedPlayer::motion)
            .unwrap_or_default();
        if saved.is_some() {
            commands.remove_resource::<SavedPlayer>();
        }
        commands
            .spawn((
                Player,
                DespawnOnExit(GameState::InGame),
                PhysicsPos {
                    prev: feet,
                    curr: feet,
                },
                look,
                velocity,
                Transform::from_translation(feet),
                Visibility::default(),
            ))
            .with_child((
                Camera3d::default(),
                msaa,
                PlayerCamera,
                IsDefaultUiCamera,
                StreamingAnchor,
                // Streaming may run before Bevy first propagates this new child transform.
                GlobalTransform::from_translation(
                    feet + Vec3::Y * Player::EYE_HEIGHT,
                ),
                CameraEnvironment::bundle(),
                Transform::from_xyz(0.0, Player::EYE_HEIGHT, 0.0),
            ));
        commands.spawn((
            Camera3d::default(),
            msaa,
            Camera {
                is_active: false,
                ..default()
            },
            SpectatorCamera,
            DespawnOnExit(GameState::InGame),
            FreeCamera::default(),
            Self::disabled_controller(),
            CameraEnvironment::bundle(),
            Transform::from_translation(feet + Vec3::Y * Player::EYE_HEIGHT),
        ));
        tracing::info!("player spawned at {}", feet);
    }
}
