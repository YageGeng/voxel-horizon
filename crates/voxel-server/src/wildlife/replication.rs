//! Per-connection wildlife lifetimes use the same bounded reliable FIFO as ground stacks.

use super::*;
use crate::drops::DropReplication;
use voxel_net::NetServer;
use voxel_protocol::{AnimalPose, ControlS2C, DatagramS2C, NetEntityId, Tick};
use voxel_world::Animal;

/// Convert one live pose to compact public motion, omitting private simulation state.
fn pose(id: NetEntityId, animal: &Animal) -> AnimalPose {
    let angle =
        (animal.yaw() * (65536. / std::f32::consts::TAU)).round() as i32;
    AnimalPose::builder()
        .id(id)
        .position(animal.position().to_array())
        .velocity(
            animal
                .velocity
                .to_array()
                .map(|v| (v * 256.).round() as i16),
        )
        .yaw(angle.cast_unsigned() as u16)
        .action(animal.action)
        .started(Tick(animal.started))
        .build()
}

/// End departing lives before admitting newcomers. Deferred baselines are recomputed next frame.
pub(crate) fn reconcile(
    mut sessions: ResMut<'_, ServerSessions>,
    players: Query<'_, '_, &ServerPlayer>,
    animals: Res<'_, Animals>,
) {
    let server_tick = Tick(sessions.tick);
    let mut visible = Vec::new();
    for (&connection, peer) in &mut sessions.peers {
        let Some(session) = &mut peer.session else {
            continue;
        };
        let Ok(player) = players.get(session.anchor) else {
            continue;
        };
        visible.clear();
        for animal in animals.active().values() {
            let Some(id) = animal.replication_id.map(NetEntityId) else {
                continue;
            };
            let known = session.known_animals.contains_key(&id);
            let distance =
                player.motion.position.distance_squared(animal.position());
            let limit = if known { 56. * 56. } else { 48. * 48. };
            if distance <= limit
                && session.chunks.sees_animal(animal.position())
            {
                // Preserve nearby followers and current observers when the 24-body cap is tight.
                let priority = (
                    distance > 9. * 9.,
                    animal.following() != Some(connection.0),
                    !known,
                );
                visible.push((priority, distance, id, animal));
            }
        }
        visible.sort_by(|a, b| {
            a.0.cmp(&b.0)
                .then(a.1.total_cmp(&b.1))
                .then(a.2.0.cmp(&b.2.0))
        });
        visible.truncate(AnimalPose::MAX_VISIBLE);
        session.known_animals.retain(|id, previous| {
            if visible.iter().any(|entry| entry.2 == *id) {
                return true;
            }
            if previous.is_some() {
                peer.controls.push_back(ControlS2C::AnimalDespawned { id: *id });
            } else {
                // The transport never saw this lifetime. Cancel both its queued baseline
                // and any meal ordered behind it before the same ID can re-enter.
                peer.controls.retain(|frame| !matches!(frame,
                    ControlS2C::AnimalSpawned { pose: AnimalPose { id: queued, .. }, .. }
                    | ControlS2C::AnimalAte { id: queued, .. } if queued == id
                ));
            }
            false
        });
        for &(_, _, id, animal) in &visible {
            if peer.controls.len() >= DropReplication::CONTROL_BACKLOG {
                break;
            }
            if let std::collections::hash_map::Entry::Vacant(entry) =
                session.known_animals.entry(id)
            {
                let pose = pose(id, animal);
                peer.controls.push_back(ControlS2C::AnimalSpawned {
                    server_tick,
                    kind: animal.kind(),
                    pose,
                    // An idle animal can still be full after interest re-entry or restart.
                    feed_cooldown: animal.cooldown(),
                });
                entry.insert(None);
            }
        }
    }
}

/// Recheck current interest before sending, including during multiple fixed steps in one frame.
pub(crate) fn broadcast(
    mut sessions: ResMut<'_, ServerSessions>,
    // Count a full lossy queue even when the snapshot is intentionally discarded.
    mut transport: crate::metrics::ServerIo<'_>,
    players: Query<'_, '_, &ServerPlayer>,
    animals: Res<'_, Animals>,
) {
    let tick = Tick(sessions.tick);
    if !tick.0.is_multiple_of(3) || animals.active().is_empty() {
        return;
    }
    let refresh = tick.0.is_multiple_of(30);
    for (&connection, peer) in &mut sessions.peers {
        let Some(session) = &mut peer.session else {
            continue;
        };
        let Ok(player) = players.get(session.anchor) else {
            continue;
        };
        let mut poses = Vec::new();
        for animal in animals.active().values() {
            let Some(id) = animal.replication_id.map(NetEntityId) else {
                continue;
            };
            let Some(Some(previous)) = session.known_animals.get_mut(&id)
            else {
                continue;
            };
            if player.motion.position.distance_squared(animal.position())
                > 56. * 56.
                || !session.chunks.sees_animal(animal.position())
            {
                continue;
            }
            let current = pose(id, animal);
            if !refresh && *previous == current {
                continue;
            }
            *previous = current;
            poses.push(current);
        }
        // The worst-case complete 24-pose frame fits in one datagram. The shared
        // encoder still verifies both the envelope size and the per-entry domains.
        if !poses.is_empty()
            && let Err(error) = transport.send_datagram(
                connection,
                DatagramS2C::AnimalsSnapshot {
                    server_tick: tick,
                    animals: poses,
                },
            )
            && !matches!(
                error,
                voxel_net::NetError::Full | voxel_net::NetError::Disconnected
            )
        {
            tracing::warn!(
                "wildlife datagram to connection {} failed: {}",
                connection.0,
                error
            );
        }
    }
}
