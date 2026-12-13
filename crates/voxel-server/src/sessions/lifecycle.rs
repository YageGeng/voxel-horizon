//! Handshake, departure and reliable control delivery.

use super::*;
use voxel_assets::{Blocks, Items};
use voxel_net::NetError;
use voxel_world::{Generator, ItemNames, StreamingAnchor, StreamingRadius};

impl WorldIdentity {
    /// Resolves the shared spawn and fingerprints ready registries once on world entry.
    pub fn initialize(
        mut commands: Commands<'_, '_>,
        blocks: Res<'_, Blocks>,
        items: Res<'_, Items>,
        generator: Res<'_, Generator>,
        mut save: Option<ResMut<'_, WorldSave>>,
    ) {
        let digest = ContentDigest::from_registry(
            &blocks.0,
            items.0.iter().map(|item| item.name.to_string()),
        );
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

impl SessionContext<'_, '_> {
    /// Maximum reliable backlog before evicting a stalled connection.
    const CONTROL_LIMIT: usize = 512;
    /// Grace period for reliable handshake rejections, in server ticks.
    const REJECTION_TICKS: u64 = 40;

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
        let radius = radius.min(self.config.view_radius);
        let spawn = self.world.spawn;
        let epoch = ChunkEpoch(conn.0);
        let mut player = ServerPlayer::new(id.clone(), spawn);
        let names = ItemNames(&self.actions.items.0);
        // A same-frame reconnect may precede publication of its disconnect checkpoint.
        if let Some(record) = self.sessions.offline.get(&id) {
            record.restore(&mut player, &names, &mut self.commands);
        } else if let Some(save) = &self.save {
            match save.read_player_checkpoint::<SavedServerPlayer>(&id) {
                Ok(Some(record)) => {
                    record.restore(&mut player, &names, &mut self.commands)
                },
                Ok(None) => {},
                Err(error) => {
                    tracing::error!(
                        "cannot restore player {}: {}",
                        id.as_str(),
                        error
                    );
                    self.transport
                        .host()
                        .disconnect(conn, "cannot restore player save".into());
                    return;
                },
            }
        }
        // An operator can remove a previously installed pack between restarts.
        if !self.catalog.allows(&player.appearance) {
            player.appearance = PlayerAppearanceWire::default();
        }
        let appearance = player.appearance.clone();
        let update = ControlS2C::PlayerAppearanceUpdated {
            player_id: id.clone(),
            appearance: appearance.clone(),
        };
        let spawn = player.motion.position;
        let pose = player.snapshot();
        let inventory = player.inventory_sync();
        let action = player.action();
        let anchor = self
            .commands
            .spawn((
                StreamingAnchor,
                // Generate and replicate the very same negotiated disk.
                StreamingRadius(radius),
                Transform::from_translation(spawn),
                player,
            ))
            .id();
        let session = ClientSession::builder()
            .action(action)
            .appearance(appearance)
            .anchor(anchor)
            .name(name)
            .id(id)
            .chunks(ChunkReplicator::new(epoch, radius))
            .build();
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
            inventory,
            self.catalog.announcement(),
            update.clone(),
        ]);
        for peer in self.sessions.peers.values_mut() {
            if let Some(other) = &peer.session {
                // A peer accepted in this poll still has a deferred anchor at the shared spawn.
                let joined = self.players.get(other.anchor).map_or_else(
                    |_| other.joined(&pose),
                    |(player, _)| other.joined(&player.snapshot()),
                );
                roster.push_back(joined);
                roster.push_back(ControlS2C::PlayerAppearanceUpdated {
                    player_id: other.id.clone(),
                    appearance: other.appearance.clone(),
                });
                roster.push_back(ControlS2C::PlayerActionUpdated {
                    player_id: other.id.clone(),
                    action: self.players.get(other.anchor).map_or_else(
                        |_| other.action.clone(),
                        |(p, _)| p.action(),
                    ),
                });
                peer.controls.push_back(session.joined(&pose));
                peer.controls.push_back(update.clone());
                peer.controls.push_back(ControlS2C::PlayerActionUpdated {
                    player_id: session.id.clone(),
                    action: session.action.clone(),
                });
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
        // Disconnect settles private items before the anchor is removed.
        if let Ok((mut player, _)) = self.players.get_mut(session.anchor) {
            player.close_menu(&mut self.commands);
            player.cancel_knapping(&mut self.commands);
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

    /// Preserves control ordering under backpressure and expires rejected or stalled peers.
    pub(super) fn flush_controls(&mut self) {
        // Coalesce sky updates to one reliable sample per second of simulated time.
        let sync_day = self.clock.elapsed().saturating_sub(*self.day_clock)
            >= Duration::from_secs(1);
        if sync_day {
            *self.day_clock = self.clock.elapsed();
        }
        let tick = self.sessions.tick;
        let mut closed = Vec::new();
        for (&conn, peer) in &mut self.sessions.peers {
            if peer.controls.len() > Self::CONTROL_LIMIT
                || peer.rejected_at.is_some_and(|start| {
                    tick.wrapping_sub(start) >= Self::REJECTION_TICKS
                })
            {
                closed.push(conn);
                continue;
            }
            // Mirrored worlds do not run simulation ticks; synchronize their sky clock.
            if peer.session.is_some() && peer.controls.is_empty() && sync_day {
                peer.controls.push_back(ControlS2C::DayTimeSync {
                    ticks: self.day.ticks,
                    advance: self.day.advance,
                });
            }
            while let Some(message) = peer.controls.front() {
                match self.transport.host().send_control(conn, message.clone())
                {
                    Ok(()) => {
                        peer.controls.pop_front();
                    },
                    Err(NetError::Full) => break,
                    Err(_) => {
                        closed.push(conn);
                        break;
                    },
                }
            }
        }
        for conn in closed {
            self.transport
                .host()
                .disconnect(conn, "session closed".into());
            self.leave(conn);
        }
    }
}
