//! Exercises the same simulation API across integrated, remote and mixed sessions.

use std::{
    collections::HashSet,
    time::{Duration, Instant},
};
use voxel_block::BlockId;
use voxel_chunk::Chunk;
use voxel_net::*;
use voxel_protocol::*;

/// Polls with a deadline so transport failures cannot hang CI.
fn wait(mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !ready() {
        assert!(Instant::now() < deadline, "transport event timed out");
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// Opens an ephemeral loopback listener.
fn listener() -> QuicServer {
    QuicServer::bind(([127, 0, 0, 1], 0).into()).expect("bind loopback")
}

/// Exercises peer-specific traffic on all three channels, including terminal events.
fn exercise(
    server: &mut dyn NetServer,
    clients: &mut [&mut dyn NetClient],
    mut events: Vec<ServerEvent>,
) {
    for (i, client) in clients.iter_mut().enumerate() {
        client
            .send_control(ControlC2S::Hello {
                content_digest: ContentDigest([0; 32]),
                display_name: i.to_string(),
                player_id: PlayerId::local(),
                view_radius: 3,
            })
            .expect("queue Hello");
        client
            .send_datagram(DatagramC2S::InputBatch {
                frames: vec![
                    PlayerInputFrame::builder()
                        .seq(InputSeq(i as u32))
                        .wish([0, 0])
                        .flags(0)
                        .pitch(1.)
                        .yaw(0.)
                        .build(),
                ],
            })
            .expect("send input");
    }
    wait(|| {
        server.poll_events(&mut events);
        events.len() >= 3 * clients.len()
    });
    let mut ids = vec![None; clients.len()];
    let mut connected = HashSet::new();
    for event in &events {
        match event {
            ServerEvent::Connected(id) => assert!(connected.insert(*id)),
            ServerEvent::Control {
                conn,
                message: ControlC2S::Hello { display_name, .. },
            } => {
                assert!(connected.contains(conn));
                let i: usize = display_name.parse().expect("client index");
                *ids.get_mut(i).expect("known client") = Some(*conn);
            },
            ServerEvent::Datagram { conn, .. } => {
                assert!(connected.contains(conn))
            },
            unexpected => {
                unreachable!("unexpected server event {unexpected:?}")
            },
        }
    }
    assert_eq!(connected.len(), clients.len());
    // All recipients share one immutable wire frame, including mixed local/QUIC runs.
    let packet = EncodedDatagram::encode(&DatagramS2C::WorldSnapshot {
        server_tick: Tick(42),
        players: vec![],
    })
    .expect("encode roster once");
    for (i, id) in ids.iter().enumerate() {
        let id = id.expect("client completed Hello");
        assert!(events.iter().any(|event| matches!(event, ServerEvent::Datagram {conn, message: DatagramC2S::InputBatch { frames }} if *conn == id && matches!(frames.as_slice(), [input] if input.seq == InputSeq(i as u32)))));
        let chunk = Chunk::from_fn(|p| BlockId((i + p.index() % 5) as u16));
        let snapshot =
            ChunkSnapshot::encode(ChunkEpoch(1), [i as i32, 0, 0], 2, &chunk)
                .expect("encode terrain");
        assert!(snapshot.payload.len() < Chunk::VOLUME);
        server
            .send_stream(id, StreamS2C::ChunkSnapshot(snapshot))
            .expect("queue terrain");
        server
            .send_control(
                id,
                ControlS2C::DayTimeSync {
                    ticks: i as u64,
                    advance: true,
                },
            )
            .expect("queue clock");
        server
            .send_encoded_datagram(id, &packet)
            .expect("send world update");
    }
    for (i, client) in clients.iter_mut().enumerate() {
        let mut received = Vec::new();
        wait(|| {
            client.poll_events(&mut received);
            received.len() >= 3
        });
        assert!(received.contains(&ClientEvent::Control(
            ControlS2C::DayTimeSync {
                ticks: i as u64,
                advance: true
            }
        )));
        assert!(received.contains(&ClientEvent::Datagram(
            DatagramS2C::WorldSnapshot {
                server_tick: Tick(42),
                players: vec![]
            }
        )));
        let snapshot = received
            .iter()
            .find_map(|e| match e {
                ClientEvent::Stream(StreamS2C::ChunkSnapshot(s)) => Some(s),
                _ => None,
            })
            .expect("terrain stream");
        assert_eq!(
            snapshot.decode(6).expect("decode terrain"),
            Chunk::from_fn(|p| BlockId((i + p.index() % 5) as u16))
        );
    }
    let (first, rest) = clients.split_first_mut().expect("at least one client");
    first.disconnect("leaving".into());
    assert!(!first.is_connected());
    events.clear();
    wait(|| {
        server.poll_events(&mut events);
        !events.is_empty()
    });
    assert_eq!(
        events,
        [ServerEvent::Disconnected {
            conn: ids.first().copied().flatten().expect("first peer"),
            reason: "leaving".into()
        }]
    );
    for (client, id) in rest.iter_mut().zip(ids.iter().skip(1)) {
        let clock = ControlS2C::DayTimeSync {
            ticks: 999,
            advance: false,
        };
        server
            .send_control(id.expect("remaining peer"), clock.clone())
            .expect("surviving connection");
        let mut received = Vec::new();
        wait(|| {
            client.poll_events(&mut received);
            !received.is_empty()
        });
        assert_eq!(received, [ClientEvent::Control(clock)]);
    }
    server.shutdown();
    for client in rest {
        let mut received = Vec::new();
        wait(|| {
            client.poll_events(&mut received);
            !received.is_empty()
        });
        assert_eq!(
            received,
            [ClientEvent::Disconnected("server shutdown".into())]
        );
        assert!(!client.is_connected());
    }
}

/// Integrated play round-trips real compressed terrain and protocol frames.
#[test]
fn integrated() {
    let (mut server, mut client) = local_pair(8);
    exercise(&mut server, &mut [&mut client], vec![]);
}

/// Distinguishes simultaneous remote sessions and independently closes them.
#[test]
fn remote_peers() {
    let mut server = listener();
    let mut first =
        QuicClient::connect(server.local_addr()).expect("first client");
    let mut second =
        QuicClient::connect(server.local_addr()).expect("second client");
    exercise(&mut server, &mut [&mut first, &mut second], vec![]);
}

/// Adds a LAN peer after the integrated peer has joined the running world.
#[test]
fn open_to_lan() {
    let (local, mut client) = local_pair(8);
    let mut server = ServerMux::new(local);
    let mut events = Vec::new();
    server.poll_events(&mut events);
    assert!(matches!(events.as_slice(), [ServerEvent::Connected(_)]));
    assert_eq!(server.local_addr(), None);
    let addr = server.attach_quic(listener()).expect("attach LAN");
    assert_eq!(server.local_addr(), Some(addr));
    let mut remote = QuicClient::connect(addr).expect("remote client");
    exercise(&mut server, &mut [&mut client, &mut remote], events);
}

/// Queue saturation preserves a terminal reason and drop generates a single event.
#[test]
fn bounded_local_close() {
    let (mut server, mut client) = local_pair(1);
    let message = ControlC2S::Disconnect {
        reason: "saved".into(),
    };
    client.send_control(message.clone()).expect("first frame");
    assert!(matches!(
        client.send_control(message.clone()),
        Err(NetError::Full)
    ));
    drop(client);
    let mut events = Vec::new();
    server.poll_events(&mut events);
    assert!(
        matches!(events.as_slice(), [ServerEvent::Connected(_), ServerEvent::Control {message: got, ..}, ServerEvent::Disconnected { .. }] if *got == message)
    );
    events.clear();
    server.poll_events(&mut events);
    assert!(events.is_empty());
}

/// A full channel short-circuits encoding. When a permit is available an
/// invalid request must release it so the next valid action can proceed.
#[test]
fn local_client_reserves_capacity_before_encoding() {
    let (mut server, mut client) = local_pair(1);
    client.send_control(ControlC2S::TriggerSwing).unwrap();
    let request = ControlC2S::RequestColumns {
        epoch: ChunkEpoch(7),
        keys: Vec::new(),
    };
    assert!(matches!(
        client.send_control(request.clone()),
        Err(NetError::Full)
    ));
    let mut events = Vec::new();
    server.poll_events(&mut events);
    assert!(matches!(
        client.send_control(request),
        Err(NetError::Protocol(_))
    ));
    client.send_control(ControlC2S::CancelMining).unwrap();
    events.clear();
    server.poll_events(&mut events);
    assert!(matches!(
        events.as_slice(),
        [ServerEvent::Control {
            message: ControlC2S::CancelMining,
            ..
        }]
    ));
}

/// An initial terrain burst cannot delay a control message beyond the next client poll.
#[test]
fn local_terrain_leaves_room_for_gameplay() {
    let (mut server, mut client) = local_pair(2048);
    let mut connected = Vec::new();
    server.poll_events(&mut connected);
    let [ServerEvent::Connected(conn)] = connected.as_slice() else {
        panic!("missing integrated connection");
    };
    let layer = StreamS2C::ChunkSnapshot(
        ChunkSnapshot::encode(
            ChunkEpoch(0),
            [0, 0, 0],
            0,
            &Chunk::Uniform(BlockId::AIR),
        )
        .expect("encode empty layer"),
    );
    let mut accepted = 0;
    while server.send_stream_ref(*conn, &layer).is_ok() {
        accepted += 1;
    }
    assert!(accepted > 0);
    let sync = ControlS2C::DayTimeSync {
        ticks: 20,
        advance: true,
    };
    server
        .send_control(*conn, sync.clone())
        .expect("queue control");
    let mut received = Vec::new();
    client.poll_events(&mut received);
    assert_eq!(received.len(), accepted + 1);
    assert_eq!(received.last(), Some(&ClientEvent::Control(sync)));
    server
        .send_stream_ref(*conn, &layer)
        .expect("resume terrain");
}

/// Shutdown releases the UDP port even if the simulation keeps the server handle.
#[test]
fn shutdown_releases_listener() {
    let mut server = listener();
    let addr = server.local_addr();
    server.shutdown();
    wait(|| std::net::UdpSocket::bind(addr).is_ok());
}

/// Dropping a remote client without explicit disconnect still closes its session.
#[test]
fn remote_drop() {
    let mut server = listener();
    let client = QuicClient::connect(server.local_addr()).expect("connect");
    let mut events = Vec::new();
    wait(|| {
        server.poll_events(&mut events);
        !events.is_empty()
    });
    let [ServerEvent::Connected(id)] = events.as_slice() else {
        unreachable!("expected one peer")
    };
    let id = *id;
    events.clear();
    drop(client);
    wait(|| {
        server.poll_events(&mut events);
        !events.is_empty()
    });
    assert!(
        matches!(events.as_slice(), [ServerEvent::Disconnected { conn, .. }] if *conn == id)
    );
}

/// The in-process path shares the server allocation and keeps subsequent edits private.
#[test]
fn integrated_columns_are_shared_until_an_edit() {
    use std::sync::Arc;
    let (local, mut client) = local_pair(2);
    let mut server = ServerMux::new(local);
    let id = ConnectionId(0);
    let mut source = Arc::new(Chunk::Uniform(BlockId(1)));
    let data = ColumnData::builder()
        .key([0, 0])
        .start(0)
        .layers(vec![(9, Arc::clone(&source))])
        .build();
    assert!(server.shares_columns(id));
    assert!(!server.shares_columns(ConnectionId(1)));
    server.send_shared_column(id, ChunkEpoch(1), data).unwrap();
    let mut messages = Vec::new();
    client.poll_events(&mut messages);
    let [ClientEvent::SharedColumn { column, .. }] = messages.as_slice() else {
        panic!("expected shared data")
    };
    assert!(Arc::ptr_eq(&source, &column.layers[0].1));
    Arc::make_mut(&mut source)
        .set(voxel_chunk::LocalPos::from_index(0).unwrap(), BlockId(2));
    assert_eq!(column.layers[0].1.uniform(), Some(BlockId(1)));
}
