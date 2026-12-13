//! Spawning the player and cameras.

mod chest;

pub(crate) use chest::StarterChest;

use bevy::camera_controller::free_camera::{FreeCamera, FreeCameraState};
use bevy::prelude::*;
use voxel_assets::{Blocks, Items};
use voxel_render::CameraEnvironment;
use voxel_state::GameState;
use voxel_world::{Generator, ItemNames, StreamingAnchor, WorldSave};

use crate::save::SavedPlayer;
use crate::{
    LocalIdentity, LocalPlayer, PhysicsPos, Player, PlayerCamera,
    PlayerIdentity, SpectatorCamera,
};

/// Chosen once at world entry; the streaming camera and all starter sites use this same cell.
#[derive(Resource)]
pub(crate) struct SpawnSite(pub(crate) IVec3);

impl SpawnSite {
    /// Resolves the spawn against generated chunks before either player or chest placement.
    pub(crate) fn prepare(
        mut commands: Commands<'_, '_>,
        generator: Res<'_, Generator>,
        blocks: Res<'_, Blocks>,
        save: Option<Res<'_, WorldSave>>,
        remote: Option<Res<'_, voxel_world::RemoteSpawn>>,
    ) {
        // A remote spawn is authoritative and requires no client terrain generation.
        if let Some(remote) = remote {
            commands.insert_resource(Self(remote.0.floor().as_ivec3()));
            return;
        }
        if let Some(spawn) = save.as_deref().and_then(|save| save.level().spawn)
        {
            tracing::debug!("restored world spawn at {:?}", spawn);
            commands.insert_resource(Self(IVec3::from_array(spawn)));
            return;
        }
        // Use the same physical clearance checks as the integrated and dedicated servers.
        let site = generator.spawn_cell(&blocks.0);
        tracing::info!(
            "selected spawn cell {} for seed {}",
            site,
            generator.config().seed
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
        remote: Option<Res<'_, voxel_world::RemoteSpawn>>,
        saved: Option<Res<'_, SavedPlayer>>,
        local_id: Res<'_, LocalIdentity>,
        items: Option<Res<'_, Items>>,
    ) {
        let feet = saved.as_deref().map_or_else(
            || site.0.as_vec3() + Vec3::new(0.5, 0., 0.5),
            SavedPlayer::position,
        );
        let feet = remote.map_or(feet, |spawn| spawn.0);
        let (look, velocity) = saved
            .as_deref()
            .map(SavedPlayer::motion)
            .unwrap_or_default();
        let (inventory, hotbar) = saved
            .as_deref()
            .zip(items.as_deref())
            .map(|(saved, items)| saved.possessions(&ItemNames(&items.0)))
            .unwrap_or_default();
        if saved.is_some() {
            commands.remove_resource::<SavedPlayer>();
        }
        commands
            .spawn((
                Player,
                LocalPlayer,
                PlayerIdentity(local_id.0.clone()),
                inventory,
                hotbar,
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
                PlayerCamera,
                voxel_audio::GAME_LISTENER,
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
        tracing::info!(
            "spawned local player {} at {}",
            local_id.0.as_str(),
            feet
        );
    }
}
