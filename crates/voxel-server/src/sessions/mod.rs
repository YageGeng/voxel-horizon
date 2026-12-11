//! Connection lifecycle, authenticated anchors and latest-pose replication.

use std::collections::{HashMap, VecDeque};

use crate::save::SavedServerPlayer;
use crate::{ServerConfig, ServerTransport, chunks::ChunkReplicator};
use crate::{ServerPlayer, actions::BlockActions};
use bevy::{ecs::system::SystemParam, prelude::*};
use std::time::Duration;
use typed_builder::TypedBuilder;
use voxel_core::PlayerId;
use voxel_net::{ConnectionId, ServerEvent};
use voxel_protocol::*;
use voxel_state::DayTime;
use voxel_world::WorldSave;

// Keep the shared ECS context here so each operation borrows the same session state.
mod broadcast;
mod dispatch;
mod lifecycle;

#[derive(Resource)]
pub(crate) struct WorldIdentity {
    pub digest: ContentDigest,
    pub spawn: Vec3,
}

#[derive(TypedBuilder)]
pub(crate) struct ClientSession {
    pub anchor: Entity,
    name: String,
    id: PlayerId,
    #[builder(default)]
    pub known_drops: HashMap<NetEntityId, voxel_inventory::ItemStack>,
    #[builder(default)]
    furnace_frame: Option<ControlS2C>,
    // Keep the current appearance available during deferred anchor creation.
    appearance: PlayerAppearanceWire,
    action: RemoteActionState,
    #[builder(default)]
    pub(crate) transfers: VecDeque<(PackHash, usize)>,
    pub chunks: ChunkReplicator,
}

impl ClientSession {
    /// Announces a joining player using the server's current position and facing.
    fn joined(&self, pose: &PlayerSnapshot) -> ControlS2C {
        ControlS2C::PlayerJoined {
            player_id: self.id.clone(),
            display_name: self.name.clone(),
            position: pose.position,
            yaw: pose.yaw,
            pitch: pose.pitch,
        }
    }
}

#[derive(Default)]
pub(crate) struct Peer {
    pub session: Option<ClientSession>,
    pub controls: VecDeque<ControlS2C>,
    // Give QUIC time to deliver the ordered rejection before closing the endpoint.
    rejected_at: Option<u64>,
}

#[derive(Resource, Default)]
pub(crate) struct ServerSessions {
    pub peers: HashMap<ConnectionId, Peer>,
    pub tick: u64,
    // Keep dirty records until publication succeeds, including empty inventories.
    pub(crate) offline: HashMap<PlayerId, SavedServerPlayer>,
}

#[derive(SystemParam, TypedBuilder)]
pub(crate) struct SessionContext<'w, 's> {
    commands: Commands<'w, 's>,
    sessions: ResMut<'w, ServerSessions>,
    transport: ResMut<'w, ServerTransport>,
    #[builder(default)]
    save: Option<Res<'w, WorldSave>>,
    catalog: Res<'w, crate::ysm::YsmCatalogStore>,
    config: Res<'w, ServerConfig>,
    world: Res<'w, WorldIdentity>,
    day: Res<'w, DayTime>,
    players: Query<'w, 's, (&'static mut ServerPlayer, &'static mut Transform)>,
    recipes: Res<'w, voxel_assets::Recipes>,
    knapping: Res<'w, voxel_assets::KnappingRecipes>,
    actions: BlockActions<'w, 's>,
    pending: Local<'s, Vec<ServerEvent>>,
    disconnected: Local<'s, bool>,
    day_clock: Local<'s, Duration>,
    clock: Res<'w, Time<Fixed>>,
}
