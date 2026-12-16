//! Ordered input dispatch and authoritative gameplay interactions.

use super::*;
use voxel_chunk::ChunkPos;
use voxel_world::SaveWorld;

impl SessionContext<'_, '_> {
    /// Drains input in delivery order, flushes reliable events, then publishes the tick.
    pub fn poll(mut ctx: SessionContext<'_, '_>) {
        // One poll is one server Update even if no fixed steps ran.
        let started = std::time::Instant::now();
        let mut events = std::mem::take(&mut *ctx.pending);
        // Buffered events precede newly arrived ones for the same connection.
        ctx.transport.poll_events(&mut events);
        ctx.dispatch(events);
        ctx.broadcast_actions();
        ctx.flush_controls();
        // Flush after the whole batch so every departing player's overflow has spawned.
        if std::mem::take(&mut *ctx.disconnected) && ctx.save.is_some() {
            ctx.commands.trigger(SaveWorld { wait: true });
        }
        ctx.metrics.sessions(started);
    }

    /// Dispatches ordered events while a newly spawned anchor awaits command application.
    pub(super) fn dispatch(&mut self, events: Vec<ServerEvent>) {
        for event in events {
            let conn = match &event {
                ServerEvent::Connected(conn)
                | ServerEvent::Disconnected { conn, .. }
                | ServerEvent::Control { conn, .. }
                | ServerEvent::Datagram { conn, .. } => *conn,
            };
            // Only a just-accepted peer needs to wait for deferred commands.
            if self
                .anchor(conn)
                .is_some_and(|anchor| !self.players.contains(anchor))
            {
                self.pending.push(event);
                continue;
            }
            match event {
                ServerEvent::Connected(id) => {
                    self.sessions.peers.entry(id).or_default();
                },
                ServerEvent::Control { conn, message } => {
                    self.control(conn, message)
                },
                ServerEvent::Disconnected { conn, .. } => self.leave(conn),
                ServerEvent::Datagram {
                    conn,
                    message: DatagramC2S::InputBatch { frames },
                } => {
                    if let Some(entity) = self.anchor(conn)
                        && let Ok((mut player, _)) =
                            self.players.get_mut(entity)
                    {
                        player.enqueue(frames);
                    }
                },
            }
        }
    }

    /// Route reliable intents in order. Handshake and disconnect are also
    /// valid before the connection owns a player.
    fn control(&mut self, conn: ConnectionId, message: ControlC2S) {
        match message {
            ControlC2S::Hello {
                content_digest,
                player_id,
                display_name,
                view_radius,
            } => {
                self.hello(
                    conn,
                    content_digest,
                    player_id,
                    display_name,
                    view_radius,
                );
            },
            ControlC2S::Disconnect { reason } => {
                self.transport.disconnect(conn, reason);
                self.leave(conn);
            },
            // An animal consumes its own sequence number and never a block receipt.
            ControlC2S::FeedAnimal {
                id,
                request_id,
                slot,
                item,
            } => self.feed(conn, id, request_id, slot, item),
            ControlC2S::StartMining { .. }
            | ControlC2S::CancelMining
            | ControlC2S::FinishMining { .. }
            | ControlC2S::PlaceBlock { .. } => {
                self.interact(conn, message);
            },
            ControlC2S::OpenContainer { .. }
            | ControlC2S::OpenInventory
            | ControlC2S::CloseContainer
            | ControlC2S::ContainerAction { .. } => {
                self.container(conn, message);
            },
            ControlC2S::SetAppearance(_)
            | ControlC2S::RequestYsmPack { .. }
            | ControlC2S::TriggerSwing
            | ControlC2S::TriggerExtraAnim { .. } => {
                self.avatar(conn, message);
            },
            ControlC2S::RequestColumns { epoch, keys } => {
                // Client ordering is only a hint. Authoritative position
                // and the negotiated radius determine terrain interest.
                if let Some(session) = self
                    .sessions
                    .peers
                    .get_mut(&conn)
                    .and_then(|peer| peer.session.as_mut())
                    && let Ok((player, _)) = self.players.get(session.anchor)
                {
                    let center = ChunkPos::from_world(
                        player.motion.position.floor().as_ivec3(),
                    )
                    .0;
                    session.chunks.request_columns(epoch, center, &keys);
                }
            },
            ControlC2S::RequestChunkResync { epoch, pos } => {
                if let Some(session) = self
                    .sessions
                    .peers
                    .get_mut(&conn)
                    .and_then(|peer| peer.session.as_mut())
                {
                    session.chunks.request(epoch, ChunkPos(pos.into()));
                }
            },
            ControlC2S::SelectHotbar { slot } => {
                if slot < 9
                    && let Some(anchor) = self.anchor(conn)
                    && let Ok((mut player, _)) = self.players.get_mut(anchor)
                    && player.hotbar != slot
                    && let Some(peer) = self.sessions.peers.get_mut(&conn)
                {
                    player.hotbar = slot;
                    player.mining = None;
                    peer.controls.push_back(player.inventory_sync());
                }
            },
            ControlC2S::DropHeld { all } => {
                if let Some(anchor) = self.anchor(conn)
                    && let Ok((mut player, _)) = self.players.get_mut(anchor)
                    && self.actions.throw(&mut player, all)
                    && let Some(peer) = self.sessions.peers.get_mut(&conn)
                {
                    peer.controls.push_back(player.inventory_sync());
                }
            },
        }
    }

    /// Only the authenticated wearer can select a model or start a clip.
    fn avatar(&mut self, conn: ConnectionId, message: ControlC2S) {
        let tick = Tick(self.sessions.tick);
        let Some(session) = self
            .sessions
            .peers
            .get_mut(&conn)
            .and_then(|peer| peer.session.as_mut())
        else {
            return;
        };
        let Ok((mut player, _)) = self.players.get_mut(session.anchor) else {
            return;
        };
        match message {
            ControlC2S::RequestYsmPack { pack_hash } => {
                self.catalog.request(&mut session.transfers, pack_hash);
            },
            ControlC2S::SetAppearance(appearance)
                if player.appearance != appearance
                    && self.catalog.allows(&appearance) =>
            {
                // Model-specific clips cannot survive a model swap.
                if appearance.model != player.appearance.model {
                    player.extra_anim = None;
                }
                player.appearance.clone_from(&appearance);
                session.appearance.clone_from(&appearance);
                let update = ControlS2C::PlayerAppearanceUpdated {
                    player_id: session.id.clone(),
                    appearance,
                };
                for peer in self
                    .sessions
                    .peers
                    .values_mut()
                    .filter(|p| p.session.is_some())
                {
                    peer.controls.push_back(update.clone());
                }
            },
            ControlC2S::TriggerSwing => player.swing_tick = Some(tick),
            ControlC2S::TriggerExtraAnim { name, locked }
                if name.as_ref().is_none_or(|s| s.len() <= 128) =>
            {
                player.extra_anim = name.map(|name| {
                    // Changing the lock alone preserves playback phase.
                    let start = player
                        .extra_anim
                        .as_ref()
                        .filter(|(old, _, lock)| {
                            old == &name && *lock != locked
                        })
                        .map_or(tick, |(_, start, _)| *start);
                    (name, start, locked)
                });
            },
            _ => {},
        }
    }

    /// Looks up the anchor only for an authenticated connection.
    fn anchor(&self, conn: ConnectionId) -> Option<Entity> {
        Some(self.sessions.peers.get(&conn)?.session.as_ref()?.anchor)
    }

    /// Settles the previous session before opening, closing or rejecting a stale action.
    fn container(&mut self, conn: ConnectionId, message: ControlC2S) {
        use crate::containers::OpenMenu;
        let Some(anchor) = self.anchor(conn) else {
            return;
        };
        let Ok((mut player, _)) = self.players.get_mut(anchor) else {
            return;
        };
        let Some(peer) = self.sessions.peers.get_mut(&conn) else {
            return;
        };
        let mut world = self.actions.world();
        if let ControlC2S::ContainerAction { op } = message
            && let Some(menu) = player.menu
            && menu.valid(&world, &player)
        {
            menu.apply(
                &mut world,
                &mut player,
                &self.recipes.0,
                op,
                &mut self.commands,
            );
            peer.controls.push_back(player.inventory_sync());
            if let Some(frame) = menu.frame(&world, &player, false) {
                if matches!(menu, OpenMenu::Chest(_) | OpenMenu::Furnace(_)) {
                    for viewer in self.sessions.peers.values_mut() {
                        if let Some(session) = &mut viewer.session
                            && (anchor == session.anchor
                                || self.players.get(session.anchor).is_ok_and(
                                    |(p, _)| {
                                        p.menu == Some(menu)
                                            && menu.valid(&world, p)
                                    },
                                ))
                        {
                            if matches!(menu, OpenMenu::Furnace(_)) {
                                session.furnace_frame = Some(frame.clone());
                            }
                            viewer.controls.push_back(frame.clone());
                        }
                    }
                } else {
                    peer.controls.push_back(frame);
                }
            }
            return;
        }
        if let Some(closed) = player.close_menu(&mut self.commands) {
            peer.controls.extend([player.inventory_sync(), closed]);
        }
        let next = match message {
            ControlC2S::OpenInventory => Some(OpenMenu::PlayerInventory),
            ControlC2S::OpenContainer { cell } => {
                OpenMenu::open(&mut world, &player, cell.into())
            },
            _ => None,
        };
        player.menu = next;
        if let Some(session) = &mut peer.session {
            session.furnace_frame = next
                .filter(|m| matches!(m, OpenMenu::Furnace(_)))
                .and_then(|m| m.frame(&world, &player, false));
        }
        if let Some(frame) = next.and_then(|m| m.frame(&world, &player, true)) {
            peer.controls.push_back(frame);
        }
    }

    /// Samples reach and furnace timers after each fixed simulation step, even during catch-up.
    pub fn tick_menus(mut ctx: SessionContext<'_, '_>) {
        ctx.refresh_interactions(None);
    }

    /// Retire interactions invalidated by a terrain edit while refreshing the existing menu viewers.
    fn refresh_interactions(&mut self, edited: Option<IVec3>) {
        let world = self.actions.world();
        for peer in self.sessions.peers.values_mut() {
            let Some(session) = &mut peer.session else {
                continue;
            };
            let Ok((mut player, _)) = self.players.get_mut(session.anchor)
            else {
                continue;
            };
            // Another player can remove and replace the same species before a
            // pending finish arrives. Compare the edited cell, not the whole chunk.
            if let Some(cell) = edited
                && player
                    .mining
                    .as_ref()
                    .is_some_and(|attempt| attempt.cell == cell)
            {
                player.mining = None;
            }
            let Some(menu) = player.menu else { continue };
            if !menu.valid(&world, &player) {
                if let Some(closed) = player.close_menu(&mut self.commands) {
                    peer.controls.extend([player.inventory_sync(), closed]);
                    session.furnace_frame = None;
                }
            } else if matches!(menu, crate::containers::OpenMenu::Furnace(_))
                && let Some(frame) = menu.frame(&world, &player, false)
                && session.furnace_frame.as_ref() != Some(&frame)
            {
                session.furnace_frame = Some(frame.clone());
                peer.controls.push_back(frame);
            }
        }
    }

    /// Takes an occupancy snapshot at the position of the interaction in the input stream.
    fn interact(&mut self, conn: ConnectionId, message: ControlC2S) {
        let Some(entity) = self.anchor(conn) else {
            return;
        };
        let tick = Tick(self.sessions.tick);
        let mut bodies = Vec::new();
        if matches!(message, ControlC2S::PlaceBlock { .. }) {
            // Move this allocation into placement, including distant bodies because a
            // connection update may change shapes beyond the clicked cell.
            bodies.reserve(
                self.animals.active().len() + self.sessions.peers.len(),
            );
            bodies.extend(
                self.animals
                    .active()
                    .values()
                    .map(voxel_world::Animal::bounds),
            );
            bodies.extend(self.sessions.peers.values().filter_map(|p| {
                self.players
                    .get(p.session.as_ref()?.anchor)
                    .ok()
                    .map(|(player, _)| player.motion.body())
            }));
        }
        if let Ok((mut player, _)) = self.players.get_mut(entity)
            && let Some(peer) = self.sessions.peers.get_mut(&conn)
        {
            let edits_terrain = matches!(
                message,
                ControlC2S::FinishMining { .. } | ControlC2S::PlaceBlock { .. }
            );
            // Placement may consume an off-hand block when the primary hand holds a tool.
            let hands = [usize::from(player.hotbar), voxel_inventory::OFFHAND];
            let held = hands.map(|slot| player.inventory.stack(slot));
            if let Some(ack) = self.actions.apply(&mut player, message, bodies)
            {
                // The acknowledgement contains the resolved destination, which can
                // differ from the clicked support. A mining start changes no terrain.
                let edited = match &ack {
                    ControlS2C::BlockActionAck {
                        accepted: true,
                        cell,
                    } => {
                        player.swing_tick = Some(tick);
                        edits_terrain.then_some(IVec3::from_array(*cell))
                    },
                    _ => None,
                };
                peer.controls.push_back(ack);
                if held != hands.map(|slot| player.inventory.stack(slot)) {
                    peer.controls.push_back(player.inventory_sync());
                }
                // Observe every accepted edit, even within one reliable input batch.
                if edited.is_some() {
                    self.refresh_interactions(edited);
                }
            }
        }
    }
}
