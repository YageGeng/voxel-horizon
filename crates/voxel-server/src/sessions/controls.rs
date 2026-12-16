//! Ordered delivery, replaceable sky samples and slow-peer eviction.

use super::*;
use voxel_net::{NetError, NetServer};

impl Peer {
    /// Replace an unsent clock or weather sample in place. Moving it to the
    /// tail on each revision would starve it behind newer reliable events.
    fn queue_sky(&mut self, frame: ControlS2C) {
        let kind = std::mem::discriminant(&frame);
        if let Some(slot) = self
            .controls
            .iter_mut()
            .find(|queued| std::mem::discriminant(*queued) == kind)
        {
            *slot = frame;
        } else {
            self.controls.push_back(frame);
        }
    }

    /// Only event traffic consumes the reliable backlog. Each replaceable
    /// sky sample occupies a separate slot at its original FIFO position.
    const CONTROL_LIMIT: usize = 512;

    /// Count event traffic only at the boundary, keeping normal ticks O(1).
    fn overloaded(&self) -> bool {
        self.controls.len() > Self::CONTROL_LIMIT
            && self
                .controls
                .iter()
                .filter(|frame| {
                    !matches!(
                        frame,
                        ControlS2C::DayTimeSync { .. }
                            | ControlS2C::WeatherSync { .. }
                    )
                })
                .nth(Self::CONTROL_LIMIT)
                .is_some()
    }

    /// Commit delivery only after the transport accepts the borrowed head.
    fn flush(
        &mut self,
        host: &mut dyn NetServer,
        conn: ConnectionId,
    ) -> Result<(), NetError> {
        while let Some(message) = self.controls.front() {
            match host.send_control_ref(conn, message) {
                Ok(()) => {
                    // Commit only the individual accepted event. Other queued controls
                    // have no bearing on an already visible animal's lossy updates.
                    let sent = self.controls.pop_front();
                    if let Some(session) = &mut self.session {
                        match sent {
                            Some(ControlS2C::WeatherSync {
                                server_tick,
                                ..
                            }) => {
                                session.delivered_weather = Some(server_tick);
                            },
                            Some(ControlS2C::AnimalSpawned {
                                pose, ..
                            }) => {
                                if let Some(previous) =
                                    session.known_animals.get_mut(&pose.id)
                                {
                                    *previous = Some(pose);
                                }
                            },
                            _ => {},
                        }
                    }
                },
                Err(NetError::Full) => break,
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }
}

impl SessionContext<'_, '_> {
    /// Grace period for reliable handshake rejections, in server ticks.
    const REJECTION_TICKS: u64 = 40;

    /// Preserves control ordering under backpressure and expires rejected or stalled peers.
    pub(super) fn flush_controls(&mut self) {
        // Coalesce sky updates to one reliable sample per second of simulated time.
        let sync_day = self.sessions.tick.wrapping_sub(*self.day_clock)
            >= u64::from(DayTime::TPS);
        if sync_day {
            *self.day_clock = self.sessions.tick;
        }
        let tick = self.sessions.tick;
        let mut closed = Vec::new();
        for (&conn, peer) in &mut self.sessions.peers {
            if peer.overloaded() {
                tracing::warn!(
                    "closing connection {} after exceeding the reliable backlog of {} events",
                    conn.0,
                    Peer::CONTROL_LIMIT
                );
                closed.push(conn);
                continue;
            }
            if peer.rejected_at.is_some_and(|start| {
                tick.wrapping_sub(start) >= Self::REJECTION_TICKS
            }) {
                closed.push(conn);
                continue;
            }
            // Mirrored worlds do not run simulation ticks; synchronize their sky clock.
            if peer.session.is_some() && sync_day {
                peer.queue_sky(ControlS2C::DayTimeSync {
                    ticks: self.day.ticks,
                    advance: self.day.advance,
                });
            }
            // Never expand a stalled queue with obsolete forecasts. Deferred
            // anchors receive their first window as soon as their transform exists.
            if let Some(session) = peer.session.as_mut()
                // The client rejects duplicate issuance ticks. Leave any
                // further change pending until the next simulation step.
                && session.delivered_weather != Some(Tick(tick))
                && let Ok((_, pose)) = self.players.get(session.anchor)
            {
                let key = WeatherKey::at(
                    pose.translation.xz().floor().as_ivec2(),
                    self.day.ticks,
                );
                if let Some(grid) = self.weather.window_since(
                    &self.generator,
                    key,
                    &mut session.forecast,
                ) {
                    peer.queue_sky(ControlS2C::WeatherSync {
                        server_tick: Tick(tick),
                        grid: Box::new(grid),
                    });
                }
            }
            // An unsent head counts as backpressure on each actual retry.
            if let Err(error) = peer.flush(&mut self.transport, conn) {
                tracing::warn!(
                    "closing connection {} after control send failed: {error}",
                    conn.0
                );
                closed.push(conn);
            }
        }
        for conn in closed {
            self.transport.disconnect(conn, "session closed".into());
            self.leave(conn);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::joined;
    use super::*;
    use bevy::ecs::system::RunSystemOnce;
    use voxel_net::{ClientEvent, NetClient};

    /// Reliable actions queued on every update cannot starve either sky sample.
    #[test]
    fn busy_peers_receive_weather_after_welcome() {
        let (mut app, mut client) = joined(128);
        let mut events = Vec::new();
        for tick in 1..=u64::from(DayTime::TPS) {
            app.world_mut()
                .run_system_once(move |mut ctx: SessionContext<'_, '_>| {
                    ctx.sessions.tick = tick;
                    let peer =
                        ctx.sessions.peers.get_mut(&ConnectionId(0)).unwrap();
                    for x in [1, 2] {
                        peer.controls.push_back(ControlS2C::BlockActionAck {
                            cell: [x, 0, 0],
                            accepted: true,
                        });
                    }
                    ctx.flush_controls();
                })
                .unwrap();
            client.poll_events(&mut events);
        }
        assert!(matches!(
            events.first(),
            Some(ClientEvent::Control(ControlS2C::Welcome { .. }))
        ));
        assert_eq!(
            events
                .iter()
                .filter(|event| matches!(
                    event,
                    ClientEvent::Control(ControlS2C::WeatherSync { .. })
                ))
                .count(),
            1
        );
        assert_eq!(
            events
                .iter()
                .filter(|event| matches!(
                    event,
                    ClientEvent::Control(ControlS2C::DayTimeSync { .. })
                ))
                .count(),
            1
        );
    }

    /// The receiver rejects repeated issuance ticks. A second poll between
    /// two fixed steps must leave a changed forecast eligible for the next tick.
    #[test]
    fn changed_forecast_waits_for_a_fresh_issue_tick() {
        let (mut app, mut client) = joined(32);
        let mut events = Vec::new();
        for (tick, time) in [(7, 0), (7, 900), (8, 900)] {
            app.world_mut().resource_mut::<DayTime>().ticks = time;
            app.world_mut()
                .run_system_once(move |mut ctx: SessionContext<'_, '_>| {
                    ctx.sessions.tick = tick;
                    ctx.flush_controls();
                })
                .unwrap();
            client.poll_events(&mut events);
        }
        let samples: Vec<_> = events
            .into_iter()
            .filter_map(|event| match event {
                ClientEvent::Control(ControlS2C::WeatherSync {
                    server_tick,
                    grid,
                }) => Some((server_tick.0, grid.key.start)),
                _ => None,
            })
            .collect();
        assert_eq!(samples, [(7, 0), (8, 900)]);
    }

    /// Coalesced sky frames keep their FIFO position while a slow link is full.
    #[test]
    fn blocked_forecast_keeps_only_the_newest_window() {
        let (mut app, mut client) = joined(1);
        let mut events = Vec::new();
        let mut latest = 0;
        for time in [0, 1000, 2000] {
            latest = time;
            app.world_mut().resource_mut::<DayTime>().ticks = time;
            app.world_mut()
                .run_system_once(|mut ctx: SessionContext<'_, '_>| {
                    ctx.flush_controls();
                    ctx.sessions
                        .peers
                        .get_mut(&ConnectionId(0))
                        .unwrap()
                        .controls
                        .push_back(ControlS2C::BlockActionAck {
                            cell: [0; 3],
                            accepted: true,
                        });
                })
                .unwrap();
        }
        for _ in 0..15 {
            client.poll_events(&mut events);
            app.world_mut()
                .run_system_once(|mut ctx: SessionContext<'_, '_>| {
                    ctx.flush_controls();
                })
                .unwrap();
        }
        let mut samples =
            events
                .iter()
                .enumerate()
                .filter_map(|(i, event)| match event {
                    ClientEvent::Control(ControlS2C::WeatherSync {
                        grid,
                        ..
                    }) => Some((i, grid.key)),
                    _ => None,
                });
        let (index, key) = samples.next().unwrap();
        assert!(samples.next().is_none());
        assert_eq!(
            key,
            WeatherKey::at(
                app.world()
                    .resource::<WorldIdentity>()
                    .spawn
                    .xz()
                    .floor()
                    .as_ivec2(),
                latest
            )
        );
        assert!(matches!(
            events.get(index + 1),
            Some(ClientEvent::Control(ControlS2C::BlockActionAck { .. }))
        ));
    }

    /// Day and weather each occupy a single replaceable slot, even when all
    /// reliable gameplay slots are full and the peer recovers on the next poll.
    #[test]
    fn sky_samples_do_not_evict_a_recovering_peer() {
        const CAPACITY: usize = 5;
        let (mut app, mut client) = joined(CAPACITY);
        let world = app.world_mut();
        // Keep the same peer and Local day clock across every recovery.
        let flush = world.register_system(
            |In(count): In<usize>, mut ctx: SessionContext<'_, '_>| {
                if count != 0 {
                    let peer =
                        ctx.sessions.peers.get_mut(&ConnectionId(0)).unwrap();
                    assert!(peer.controls.is_empty());
                    peer.controls.extend((0..count).map(|x| {
                        ControlS2C::BlockActionAck {
                            cell: [x as i32, 0, 0],
                            accepted: true,
                        }
                    }));
                }
                ctx.flush_controls();
            },
        );
        let mut events = Vec::new();
        world.resource_mut::<DayTime>().ticks = 0;
        world.resource_mut::<ServerSessions>().tick = 1;
        world.run_system_with(flush, 0).unwrap();
        client.poll_events(&mut events);
        assert!(matches!(
            events.first(),
            Some(ClientEvent::Control(ControlS2C::Welcome { .. }))
        ));
        assert_eq!(events.len(), CAPACITY);

        let mut tick = 0;
        for (regular, new_time, forecast) in [
            (510, 900, true),
            (511, 1800, true),
            (512, 1800, false),
            (512, 2700, true),
        ] {
            // Occupy the transport, then trigger a fresh clock sample and
            // (unless time is held) a new forecast behind the real actions.
            world.run_system_with(flush, CAPACITY).unwrap();
            tick += u64::from(DayTime::TPS);
            world.resource_mut::<ServerSessions>().tick = tick;
            world.resource_mut::<DayTime>().ticks = new_time;
            world.run_system_with(flush, regular).unwrap();
            events.clear();
            client.poll_events(&mut events);
            assert_eq!(events.len(), CAPACITY);

            events.clear();
            world.resource_mut::<ServerSessions>().tick = tick + 1;
            let expected = regular + 1 + usize::from(forecast);
            for _ in 0..=expected.div_ceil(CAPACITY) {
                world.run_system_with(flush, 0).unwrap();
                client.poll_events(&mut events);
            }
            assert!(client.is_connected(), "{regular} actions at {new_time}");
            assert_eq!(events.len(), expected);
            let (acks, sky) = events.split_at(regular);
            for (x, event) in acks.iter().enumerate() {
                assert!(matches!(event, ClientEvent::Control(
                    ControlS2C::BlockActionAck { cell, .. }
                ) if cell[0] == x as i32));
            }
            assert!(matches!(sky.first(), Some(ClientEvent::Control(
                ControlS2C::DayTimeSync { ticks, .. }
            )) if *ticks == new_time));
            if forecast {
                assert!(matches!(sky.last(), Some(ClientEvent::Control(
                    ControlS2C::WeatherSync { server_tick, grid }
                )) if server_tick.0 == tick && grid.key.start == new_time));
            }
        }

        // Only a real event overflow closes the recovered connection.
        world.run_system_with(flush, 513).unwrap();
        assert!(!client.is_connected());
    }
}
