//! Replication of changed action frames and the authoritative roster.

use super::*;
use voxel_net::{EncodedDatagram, NetError, NetServer};

impl SessionContext<'_, '_> {
    /// Queues only changed public frames, including inventory changes made outside dispatch.
    pub(super) fn broadcast_actions(&mut self) {
        let mut updates = Vec::new();
        for session in self
            .sessions
            .peers
            .values_mut()
            .filter_map(|p| p.session.as_mut())
        {
            if let Ok((player, _)) = self.players.get(session.anchor) {
                let action = player.action();
                if action != session.action {
                    session.action.clone_from(&action);
                    updates.push(ControlS2C::PlayerActionUpdated {
                        player_id: session.id.clone(),
                        action,
                    });
                }
            }
        }
        for peer in self
            .sessions
            .peers
            .values_mut()
            .filter(|p| p.session.is_some())
        {
            peer.controls.extend(updates.iter().cloned());
        }
    }
}

impl ServerSessions {
    /// Publishes the latest tick after reliable messages have had a chance to use queue space.
    pub fn broadcast(
        sessions: Res<'_, Self>,
        players: Query<'_, '_, &ServerPlayer>,
        // Observe each roster enqueue, including dropped best-effort frames.
        mut transport: ServerIo<'_>,
    ) {
        if let Err(error) = sessions.broadcast_roster(&players, &mut transport)
        {
            tracing::warn!("could not encode player roster: {}", error);
        }
    }

    /// Packs variable-width roster entries against the complete framed datagram limit.
    fn broadcast_roster(
        &self,
        players: &Query<'_, '_, &ServerPlayer>,
        host: &mut dyn NetServer,
    ) -> Result<(), NetError> {
        let tick = Tick(self.tick);
        let header = DatagramS2C::roster_header_size(tick)?;
        let mut batch = Vec::new();
        let mut bytes = 0;
        for session in
            self.peers.values().filter_map(|peer| peer.session.as_ref())
        {
            let Ok(player) = players.get(session.anchor) else {
                continue;
            };
            let pose = player.snapshot();
            let size = pose.wire_size()?;
            if !batch.is_empty()
                && DatagramS2C::roster_frame_size(
                    header,
                    batch.len() + 1,
                    bytes + size,
                )? > MAX_DATAGRAM_BYTES
            {
                self.send_roster(host, std::mem::take(&mut batch))?;
                bytes = 0;
            }
            bytes += size;
            batch.push(pose);
        }
        if !batch.is_empty() {
            self.send_roster(host, batch)?;
        }
        Ok(())
    }

    /// Shares one encoded roster frame across peers that have received their introductions.
    fn send_roster(
        &self,
        host: &mut dyn NetServer,
        players: Vec<PlayerSnapshot>,
    ) -> Result<(), NetError> {
        let packet = EncodedDatagram::encode(&DatagramS2C::WorldSnapshot {
            server_tick: Tick(self.tick),
            players,
        })?;
        for (&conn, peer) in &self.peers {
            if peer.session.is_some() && peer.controls.is_empty() {
                match host.send_encoded_datagram(conn, &packet) {
                    Ok(()) | Err(NetError::Full | NetError::Disconnected) => {},
                    Err(error) => tracing::warn!(
                        "could not send player roster to connection {}: {}",
                        conn.0,
                        error
                    ),
                }
            }
        }
        Ok(())
    }
}
