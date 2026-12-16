//! World identity, player admission and departure.

use super::*;
use voxel_assets::{Blocks, GameplayHash, Items, WorldgenSettings};
use voxel_world::{
    Generator, ItemNames, SaveError, StreamingAnchor, StreamingRadius,
};

impl WorldIdentity {
    /// Resolves the shared spawn and fingerprints ready registries once on world entry.
    pub fn initialize(
        mut commands: Commands<'_, '_>,
        blocks: Res<'_, Blocks>,
        items: Res<'_, Items>,
        (gameplay, settings): (
            Res<'_, GameplayHash>,
            Res<'_, WorldgenSettings>,
        ),
        generator: Res<'_, Generator>,
        mut save: Option<ResMut<'_, WorldSave>>,
    ) {
        let digest =
            crate::session_digest(&blocks, &items, *gameplay, &settings);
        let cell = save
            .as_ref()
            .and_then(|save| save.level().spawn)
            .map(IVec3::from_array)
            .unwrap_or_else(|| {
                // Regional relief and crowns can intersect the initial camera at the origin.
                let cell = generator.spawn_cell(&blocks.0);
                if let Some(save) = &mut save {
                    save.set_spawn(cell);
                }
                cell
            });
        commands.insert_resource(Self {
            digest,
            spawn: cell.as_vec3() + Vec3::new(0.5, 0., 0.5),
        });
    }
}

/// The roster needs just the position and facing while an anchor is deferred.
#[derive(Clone, Copy)]
pub(super) struct JoinPose {
    position: [f32; 3],
    yaw: f32,
    pitch: f32,
}

impl From<&ServerPlayer> for JoinPose {
    /// Capture the same public pose used by the live roster.
    fn from(player: &ServerPlayer) -> Self {
        Self {
            position: player.motion.position.to_array(),
            yaw: player.yaw,
            pitch: player.pitch,
        }
    }
}

impl ClientSession {
    /// Every viewer receives identity, appearance and action in this order.
    fn introduction(&self, live: Option<&ServerPlayer>) -> [ControlS2C; 3] {
        let pose = live.map_or(self.initial_pose, JoinPose::from);
        [
            ControlS2C::PlayerJoined {
                player_id: self.id.clone(),
                display_name: self.name.clone(),
                position: pose.position,
                yaw: pose.yaw,
                pitch: pose.pitch,
            },
            ControlS2C::PlayerAppearanceUpdated {
                player_id: self.id.clone(),
                appearance: self.appearance.clone(),
            },
            ControlS2C::PlayerActionUpdated {
                player_id: self.id.clone(),
                action: live
                    .map_or_else(|| self.action.clone(), ServerPlayer::action),
            },
        ]
    }
}

impl SessionContext<'_, '_> {
    /// Validates one new identity before allocating its terrain or advertising it to peers.
    pub(super) fn hello(
        &mut self,
        conn: ConnectionId,
        digest: ContentDigest,
        id: PlayerId,
        name: String,
        radius: u8,
    ) {
        let Some(peer) = self.sessions.peers.get(&conn) else {
            return;
        };
        if peer.session.is_some() || peer.rejected_at.is_some() {
            return;
        }
        let active = self
            .sessions
            .peers
            .values()
            .filter_map(|peer| peer.session.as_ref());
        let rejection = if digest != self.world.digest {
            Some(RejectReason::ContentMismatch)
        } else if name.trim().is_empty() {
            Some(RejectReason::InvalidName)
        } else if active.clone().any(|s| s.id == id) {
            Some(RejectReason::DuplicatePlayerId)
        } else if active.count() >= self.config.max_players {
            Some(RejectReason::ServerFull)
        } else {
            None
        };
        if let Some(reason) = rejection {
            let tick = self.sessions.tick;
            if let Some(peer) = self.sessions.peers.get_mut(&conn) {
                peer.controls.push_back(ControlS2C::Reject { reason });
                peer.rejected_at = Some(tick);
            }
            return;
        }
        match self.restore_player(&id) {
            Ok(player) => self.join(conn, name, radius, player),
            Err(error) => {
                tracing::error!(
                    "cannot restore player {}: {error}",
                    id.as_str()
                );
                // Use the same endpoint as the metered session sends.
                self.transport
                    .disconnect(conn, "cannot restore player save".into());
            },
        }
    }

    /// A same-frame reconnect can precede publication of the disconnect
    /// checkpoint. Prefer the settled in-memory record in that case.
    fn restore_player(
        &mut self,
        id: &PlayerId,
    ) -> Result<ServerPlayer, SaveError> {
        let mut player = ServerPlayer::new(id.clone(), self.world.spawn);
        let names = ItemNames(&self.actions.items.0);
        if let Some(record) = self.sessions.offline.get(id) {
            record.restore(&mut player, &names, &mut self.commands);
        } else if let Some(save) = &self.save
            && let Some(record) =
                save.read_player_checkpoint::<SavedServerPlayer>(id)?
        {
            record.restore(&mut player, &names, &mut self.commands);
        }
        // An operator can remove a previously installed pack between restarts.
        if !self.catalog.allows(&player.appearance) {
            player.appearance = PlayerAppearanceWire::default();
        }
        Ok(player)
    }

    /// Publish one complete baseline before announcing the new player to peers.
    fn join(
        &mut self,
        conn: ConnectionId,
        name: String,
        radius: u8,
        player: ServerPlayer,
    ) {
        let radius = radius.min(self.config.view_radius);
        let epoch = ChunkEpoch(conn.0);
        let spawn = player.motion.position;
        let mut roster = VecDeque::from([
            ControlS2C::Welcome {
                session_id: SessionId(conn.0),
                world_name: self.config.world_name.clone(),
                seed: self.config.seed,
                day_time: self.day.ticks,
                advance_time: self.day.advance,
                spawn: spawn.to_array(),
                view_radius: radius,
                server_tick: Tick(self.sessions.tick),
                chunk_epoch: epoch,
            },
            player.inventory_sync(),
            self.catalog.announcement(),
            ControlS2C::PlayerAppearanceUpdated {
                player_id: player.id.clone(),
                appearance: player.appearance.clone(),
            },
        ]);
        let session = ClientSession::builder()
            .id(player.id.clone())
            .name(name)
            .initial_pose(JoinPose::from(&player))
            .action(player.action())
            .appearance(player.appearance.clone())
            .chunks(ChunkReplicator::new(epoch, radius))
            // Generate and replicate the very same negotiated disk.
            .anchor(self.commands.spawn((
                StreamingAnchor,
                StreamingRadius(radius),
                Transform::from_translation(spawn),
                player,
            )).id())
            .build();
        for peer in self.sessions.peers.values_mut() {
            if let Some(other) = &peer.session {
                let live = self
                    .players
                    .get(other.anchor)
                    .ok()
                    .map(|(player, _)| player);
                roster.extend(other.introduction(live));
                peer.controls.extend(session.introduction(None));
            }
        }
        if let Some(peer) = self.sessions.peers.get_mut(&conn) {
            tracing::info!(
                "player {} joined connection {}",
                session.id.as_str(),
                conn.0
            );
            peer.controls = roster;
            peer.session = Some(session);
        }
    }

    /// Removes the anchor immediately from the next streaming plan and updates the roster.
    pub(super) fn leave(&mut self, conn: ConnectionId) {
        let Some(session) =
            self.sessions.peers.remove(&conn).and_then(|p| p.session)
        else {
            return;
        };
        // Clear temporary leadership even when the next join is in this same control batch.
        for animal in self.animals.live_mut() {
            animal.forget(conn.0, self.sessions.tick);
        }
        // Disconnect settles private items before the anchor is removed.
        if let Ok((mut player, _)) = self.players.get_mut(session.anchor) {
            player.close_menu(&mut self.commands);
            self.sessions.offline.insert(
                session.id.clone(),
                SavedServerPlayer::capture(
                    &player,
                    &ItemNames(&self.actions.items.0),
                ),
            );
        }
        self.commands.entity(session.anchor).despawn();
        *self.disconnected = true;
        tracing::info!(
            "player {} left connection {}",
            session.id.as_str(),
            conn.0
        );
        for peer in self
            .sessions
            .peers
            .values_mut()
            .filter(|p| p.session.is_some())
        {
            peer.controls.push_back(ControlS2C::PlayerLeft {
                player_id: session.id.clone(),
            });
        }
    }
}
