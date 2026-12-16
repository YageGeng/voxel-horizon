//! Hand the settled online population to the simulation without exposing any transport state.

mod replication;
pub(crate) use replication::{broadcast, reconcile};

use bevy::prelude::*;
use voxel_world::{AnimalTerrain, AnimalVisitor, Animals};

use crate::{ServerPlayer, sessions::ServerSessions};

/// Snapshot authenticated players in stable connection order after movement and pickup.
pub(crate) fn simulate(
    sessions: Res<'_, ServerSessions>,
    players: Query<'_, '_, &ServerPlayer>,
    terrain: AnimalTerrain<'_, '_>,
    mut animals: ResMut<'_, Animals>,
    mut ids: ResMut<'_, crate::drops::NextNetEntityId>,
    mut metrics: ResMut<'_, crate::metrics::ServerTickMetrics>,
) {
    // This set begins only after physics, pickup and terrain have all settled.
    let began = std::time::Instant::now();
    let mut visitors: Vec<_> = sessions
        .peers
        .iter()
        .filter_map(|(id, peer)| {
            let player = players.get(peer.session.as_ref()?.anchor).ok()?;
            let hand = player
                .inventory
                .stack(usize::from(player.hotbar))
                .filter(|stack| stack.is_valid() && player.menu.is_none())
                .map(|stack| stack.item.id());
            Some(AnimalVisitor {
                id: id.0,
                position: player.motion.position,
                hand,
            })
        })
        .collect();
    visitors.sort_unstable_by_key(|visitor| visitor.id);
    animals.step(&terrain, &visitors, sessions.tick);
    // Only active lifetimes receive a network identity. Waking never reuses one.
    for life in animals
        .live_mut()
        .filter(|life| life.replication_id.is_none())
    {
        life.replication_id = ids.allocate().map(|id| id.0);
    }
    metrics.wildlife(began);
}
