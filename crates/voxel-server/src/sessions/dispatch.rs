//! Ordered input dispatch and authoritative gameplay interactions.

use super::*;
use voxel_chunk::ChunkPos;
use voxel_world::SaveWorld;

impl SessionContext<'_, '_> {
    /// Drains input in delivery order, flushes reliable events, then publishes the tick.
    pub fn poll(mut ctx: SessionContext<'_, '_>) {
        let mut events = std::mem::take(&mut *ctx.pending);
        // Buffered events precede newly arrived ones for the same connection.
        ctx.transport.host().poll_events(&mut events);
        ctx.dispatch(events);
        ctx.broadcast_actions();
        ctx.flush_controls();
        // Flush after the whole batch so every departing player's overflow has spawned.
        if std::mem::take(&mut *ctx.disconnected) && ctx.save.is_some() {
            ctx.commands.trigger(SaveWorld { wait: true });
        }
    }

    /// Dispatches ordered events while a newly spawned anchor awaits command application.
    fn dispatch(&mut self, events: Vec<ServerEvent>) {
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
                ServerEvent::Control {
                    conn,
                    message:
                        ControlC2S::Hello {
                            content_digest,
                            player_id,
                            display_name,
                            view_radius,
                        },
                } => {
                    self.hello(
                        conn,
                        content_digest,
                        player_id,
                        display_name,
                        view_radius,
                    );
                },
                // The client's ordered list is a hint. Only the authoritative player
                // position and the negotiated view radius grant terrain interest.
                ServerEvent::Control {
                    conn,
                    message: ControlC2S::RequestColumns { epoch, keys },
                } => {
                    if let Some(session) = self
                        .sessions
                        .peers
                        .get_mut(&conn)
                        .and_then(|peer| peer.session.as_mut())
                        && let Ok((player, _)) =
                            self.players.get(session.anchor)
                    {
                        let center = ChunkPos::from_world(
                            player.motion.position.floor().as_ivec3(),
                        )
                        .0;
                        session.chunks.request_columns(epoch, center, &keys);
                    }
                },
                ServerEvent::Control {
                    conn,
                    message: ControlC2S::RequestChunkResync { epoch, pos },
                } => {
                    if let Some(session) = self
                        .sessions
                        .peers
                        .get_mut(&conn)
                        .and_then(|p| p.session.as_mut())
                    {
                        session.chunks.request(epoch, ChunkPos(pos.into()));
                    }
                },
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
                ServerEvent::Control {
                    conn,
                    message:
                        message @ (ControlC2S::StartMining { .. }
                        | ControlC2S::CancelMining
                        | ControlC2S::FinishMining { .. }
                        | ControlC2S::PlaceBlock { .. }),
                } => {
                    self.interact(conn, message);
                },
                ServerEvent::Control {
                    conn,
                    message: ControlC2S::SelectHotbar { slot },
                } => {
                    if slot < 9
                        && let Some(anchor) = self.anchor(conn)
                        && let Ok((mut p, _)) = self.players.get_mut(anchor)
                        && p.knapping.is_none()
                        && p.hotbar != slot
                    {
                        p.hotbar = slot;
                        p.mining = None;
                        if let Some(peer) = self.sessions.peers.get_mut(&conn) {
                            peer.controls.push_back(p.inventory_sync());
                        }
                    }
                },
                ServerEvent::Control {
                    conn,
                    message: ControlC2S::DropHeld { all },
                } => {
                    if let Some(anchor) = self.anchor(conn)
                        && let Ok((mut p, _)) = self.players.get_mut(anchor)
                        && p.knapping.is_none()
                        && self.actions.throw(&mut p, all)
                        && let Some(peer) = self.sessions.peers.get_mut(&conn)
                    {
                        peer.controls.push_back(p.inventory_sync());
                    }
                },
                ServerEvent::Control {
                    conn,
                    message:
                        message @ (ControlC2S::OpenContainer { .. }
                        | ControlC2S::OpenInventory
                        | ControlC2S::CloseContainer
                        | ControlC2S::ContainerAction { .. }),
                } => self.container(conn, message),
                ServerEvent::Control {
                    conn,
                    message:
                        message @ (ControlC2S::StartKnapping
                        | ControlC2S::ChooseKnappingRecipe { .. }
                        | ControlC2S::KnapStrike { .. }
                        | ControlC2S::CancelKnapping),
                } => {
                    if let Some(anchor) = self.anchor(conn)
                        && let Ok((mut player, _)) =
                            self.players.get_mut(anchor)
                        && let Some(peer) = self.sessions.peers.get_mut(&conn)
                    {
                        player.knap(
                            message,
                            &self.knapping,
                            &mut self.commands,
                            &mut peer.controls,
                        );
                    }
                },
                ServerEvent::Control {
                    conn,
                    message: ControlC2S::SetAppearance(appearance),
                } => {
                    if self.catalog.allows(&appearance)
                        && let Some(session) = self
                            .sessions
                            .peers
                            .get_mut(&conn)
                            .and_then(|p| p.session.as_mut())
                        && let Ok((mut player, _)) =
                            self.players.get_mut(session.anchor)
                        && player.appearance != appearance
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
                    }
                },
                ServerEvent::Control {
                    conn,
                    message: ControlC2S::RequestYsmPack { pack_hash },
                } => {
                    if let Some(session) = self
                        .sessions
                        .peers
                        .get_mut(&conn)
                        .and_then(|p| p.session.as_mut())
                    {
                        self.catalog.request(&mut session.transfers, pack_hash);
                    }
                },
                ServerEvent::Control {
                    conn,
                    message: ControlC2S::TriggerSwing,
                } => {
                    if let Some(entity) = self.anchor(conn)
                        && let Ok((mut player, _)) =
                            self.players.get_mut(entity)
                    {
                        player.swing_tick = Some(Tick(self.sessions.tick));
                    }
                },
                ServerEvent::Control {
                    conn,
                    message: ControlC2S::TriggerExtraAnim { name, locked },
                } => {
                    if name.as_ref().is_none_or(|s| s.len() <= 128)
                        && let Some(entity) = self.anchor(conn)
                        && let Ok((mut player, _)) =
                            self.players.get_mut(entity)
                    {
                        let tick = Tick(self.sessions.tick);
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
                    }
                },
                ServerEvent::Disconnected { conn, .. } => self.leave(conn),
                ServerEvent::Control {
                    conn,
                    message: ControlC2S::Disconnect { reason },
                } => {
                    self.transport.host().disconnect(conn, reason);
                    self.leave(conn);
                },
            }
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
        // The flake owns both hands until cancellation or completion.
        if player.knapping.is_some() {
            return;
        }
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
        ctx.refresh_menus();
    }

    /// Evicts invalid viewers and sends changed furnace baselines between actions.
    fn refresh_menus(&mut self) {
        let world = self.actions.world();
        for peer in self.sessions.peers.values_mut() {
            let Some(session) = &mut peer.session else {
                continue;
            };
            let Ok((mut player, _)) = self.players.get_mut(session.anchor)
            else {
                continue;
            };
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
            if player.knapping.is_some() {
                return;
            }
            let edits_terrain = matches!(
                message,
                ControlC2S::FinishMining { .. } | ControlC2S::PlaceBlock { .. }
            );
            let held = player.inventory.stack(player.hotbar.into());
            if let Some(ack) =
                self.actions.apply(&mut player, message, bodies.into_iter())
            {
                let edited = edits_terrain
                    && matches!(
                        ack,
                        ControlS2C::BlockActionAck { accepted: true, .. }
                    );
                // Stamp only actions accepted by the authoritative world.
                if matches!(
                    ack,
                    ControlS2C::BlockActionAck { accepted: true, .. }
                ) {
                    player.swing_tick = Some(tick);
                }
                peer.controls.push_back(ack);
                if held != player.inventory.stack(player.hotbar.into()) {
                    peer.controls.push_back(player.inventory_sync());
                }
                // A table may be removed and reinstalled within one reliable input batch.
                if edited {
                    self.refresh_menus();
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::ecs::system::RunSystemOnce;
    use voxel_assets::ContentRules;
    use voxel_net::{ServerMux, local_pair};

    /// A joining peer retains its suffix while another online peer can leave in the same poll.
    #[test]
    fn deferred_anchor_only_blocks_its_own_events() {
        let mut rules = ContentRules::load_dir(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../assets/content"),
        )
        .expect("pack");
        // Handshake ordering does not depend on generating a whole continent.
        rules.worldgen.0 =
            include_str!("../../../voxel-worldgen/tests/fixtures/flat.json")
                .into();
        let (server, _client) = local_pair(8);
        let mut app = ServerConfig::builder()
            .world_name("test".into())
            .seed(1)
            .view_radius(1)
            .build()
            .into_app(
                rules,
                ServerTransport::Integrated(ServerMux::new(server)),
            )
            .expect("app");
        app.update();
        let online = ConnectionId(0);
        let joining = ConnectionId(1);
        let hello = |id, name: &str, digest| ServerEvent::Control {
            conn: id,
            message: ControlC2S::Hello {
                content_digest: digest,
                player_id: PlayerId::new(name).expect("id"),
                display_name: name.into(),
                view_radius: 1,
            },
        };
        let digest = app.world().resource::<WorldIdentity>().digest;

        app.world_mut()
            .run_system_once(move |mut ctx: SessionContext<'_, '_>| {
                ctx.dispatch(vec![
                    ServerEvent::Connected(online),
                    hello(online, "online", digest),
                ]);
            })
            .expect("install online anchor");

        app.world_mut().run_system_once(move |mut ctx: SessionContext<'_, '_>| {
            ctx.dispatch(vec![ServerEvent::Connected(joining), hello(joining, "joining", digest),
                ServerEvent::Disconnected { conn: joining, reason: String::new() },
                ServerEvent::Disconnected { conn: online, reason: String::new() }]);
            assert!(!ctx.sessions.peers.contains_key(&online));
            assert!(matches!(ctx.pending.as_slice(), [ServerEvent::Disconnected { conn, .. }] if *conn == joining));
        }).expect("dispatch interleaved events");
    }
}
