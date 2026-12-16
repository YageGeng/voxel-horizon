//! End-to-end checks of channel schemas and frame boundaries.

use voxel_protocol::*;

/// Encodes with the channel budget and verifies the LE prefix and typed payload.
fn roundtrip<T: WireMessage + std::fmt::Debug + PartialEq>(message: T) {
    let frame = encode_frame(&message).expect("encode valid message");
    assert_eq!(
        frame.first_chunk::<4>().expect("length prefix"),
        &((frame.len() - 4) as u32).to_le_bytes()
    );
    assert_eq!(
        decode_frame::<T>(&frame).expect("decode valid frame"),
        message
    );
}

/// Reject pre-wildlife clients before decoding any gameplay command or greeting.
#[test]
fn wildlife_requires_version_twenty() {
    assert_eq!(PROTOCOL_VERSION, 20);
    let hello = ControlC2S::Hello {
        content_digest: ContentDigest([0; 32]),
        player_id: PlayerId::local(),
        display_name: "Visitor".into(),
        view_radius: 4,
    };
    let mut frame = encode_frame(&hello).expect("greeting");
    assert_eq!(decode_frame::<ControlC2S>(&frame).unwrap(), hello);
    for old in [17, 18, 19] {
        *frame.get_mut(4).expect("one-byte envelope version") = old;
        assert!(matches!(
            decode_frame::<ControlC2S>(&frame),
            Err(ProtocolError::VersionMismatch(v)) if v == u32::from(old)
        ));
    }
}

/// Receipts span multiple stacks but never exceed the storage filled in one tick.
#[test]
fn pickup_limits_apply_to_both_wire_directions() {
    let receipt = |entries| ControlS2C::PickupReceipt {
        server_tick: Tick(u64::MAX),
        entries,
    };
    let line = PickupLine {
        item: u16::MAX,
        durability: None,
        count: 256,
    };
    roundtrip(receipt(vec![line]));
    let full: Vec<_> = (0..36)
        .map(|i| PickupLine {
            durability: Some(u16::MAX - i),
            count: 255,
            ..line
        })
        .collect();
    let frame = receipt(full.clone());
    assert!(encode_frame(&frame).expect("largest receipt").len() < 512);
    roundtrip(frame);
    let mut extra = full;
    extra.push(PickupLine { count: 1, ..line });
    for entries in [
        vec![],
        extra,
        vec![PickupLine { count: 0, ..line }],
        vec![PickupLine { item: 0, ..line }],
        vec![line, PickupLine { count: 1, ..line }],
        vec![
            line,
            PickupLine {
                item: 1,
                count: 9180 - 255,
                ..line
            },
        ],
    ] {
        let payload = receipt(entries);
        assert!(matches!(
            encode_frame(&payload),
            Err(ProtocolError::InvalidPickup)
        ));
        // Bypass send validation to cover a malformed peer on the receiving side.
        let body = postcard::to_allocvec(&Envelope {
            protocol_version: PROTOCOL_VERSION,
            payload,
        })
        .expect("raw receipt");
        let mut bytes = (body.len() as u32).to_le_bytes().to_vec();
        bytes.extend(body);
        assert!(matches!(
            decode_frame::<ControlS2C>(&bytes),
            Err(ProtocolError::InvalidPickup)
        ));
    }
}

/// Exercises every message and rejection reason.
#[test]
fn messages_roundtrip() {
    let id = PlayerId::local();
    // Exercise all v6 channels with non-default appearance and action state.
    let hash = PackHash([0xab; 32]);
    assert_eq!(hash.to_hex(), "ab".repeat(32));
    let appearance = PlayerAppearanceWire::builder()
        .model("model.zip".into())
        .texture("blue".into())
        .config_values(vec![
            ("speed".into(), ConfigValueWire::Float(1.25)),
            ("visor".into(), ConfigValueWire::Bool(true)),
            ("style".into(), ConfigValueWire::Int(3)),
        ])
        .build();
    roundtrip(ControlC2S::RequestYsmPack { pack_hash: hash });
    roundtrip(ControlC2S::SetAppearance(appearance.clone()));
    roundtrip(ControlC2S::TriggerSwing);
    roundtrip(ControlC2S::TriggerExtraAnim {
        name: Some("wave".into()),
        locked: true,
    });
    roundtrip(ControlS2C::PlayerAppearanceUpdated {
        player_id: id.clone(),
        appearance,
    });
    roundtrip(ControlS2C::PlayerActionUpdated {
        player_id: id.clone(),
        action: RemoteActionState::builder()
            .swing_tick(Some(Tick(3)))
            .extra_anim(Some(("wave".into(), Tick(4), true)))
            .build(),
    });
    roundtrip(ControlS2C::YsmCatalog {
        packs: vec![
            YsmPackEntry::builder()
                .model_id("model.zip".into())
                .pack_hash(hash)
                .byte_len(42)
                .textures(vec!["blue".into()])
                .build(),
        ],
    });
    let chunk = |offset, total_len, len| StreamS2C::YsmPackChunk {
        pack_hash: hash,
        offset,
        total_len,
        data: vec![42; len],
    };
    roundtrip(chunk(0, MAX_YSM_PACK_BYTES as u32, MAX_YSM_CHUNK_BYTES));
    for invalid in [
        chunk(0, 0, 0),
        chunk(u32::MAX, 32, 1),
        chunk(32, 32, 1),
        chunk(0, MAX_YSM_PACK_BYTES as u32 + 1, 1),
        chunk(0, MAX_YSM_PACK_BYTES as u32, MAX_YSM_CHUNK_BYTES + 1),
    ] {
        encode_frame(&invalid).expect_err("invalid YSM range");
    }
    roundtrip(ControlC2S::Hello {
        content_digest: ContentDigest([7; 32]),
        player_id: id.clone(),
        display_name: "雪".into(),
        view_radius: 8,
    });
    roundtrip(ControlC2S::Disconnect {
        reason: "bye".into(),
    });
    let cell = [-1, 20, 3];
    let stack = WireItemStack {
        item: 512,
        count: 1,
        durability: Some(131),
    };
    let slots = vec![(36, stack)];
    let id_drop = NetEntityId(u64::MAX);
    let furnace = Some(
        FurnaceProgress::builder()
            .burn_remaining(120)
            .burn_total(400)
            .cook_progress(82)
            .cook_total(200)
            .build(),
    );
    for op in [
        ContainerOp::Click(ContainerSlot::Player(36)),
        ContainerOp::Swap(ContainerSlot::Chest(3), ContainerSlot::Carried),
        ContainerOp::Half(ContainerSlot::Furnace(2)),
        ContainerOp::QuickMove(ContainerSlot::CraftingGrid(8)),
        ContainerOp::Click(ContainerSlot::CraftingOutput),
        ContainerOp::Craft { all: true },
        ContainerOp::DropCarried { all: false },
    ] {
        roundtrip(ControlC2S::ContainerAction { op });
    }
    for message in [
        ControlC2S::SelectHotbar { slot: 8 },
        ControlC2S::DropHeld { all: true },
        ControlC2S::OpenContainer { cell },
        ControlC2S::OpenInventory,
        ControlC2S::CloseContainer,
    ] {
        roundtrip(message);
    }
    for kind in [
        ContainerKind::Chest,
        ContainerKind::Furnace,
        ContainerKind::PlayerInventory,
        ContainerKind::CraftingTable,
    ] {
        roundtrip(ControlS2C::ContainerOpened {
            kind,
            cell,
            generation: 42,
            slots: slots.clone(),
            furnace,
        });
    }
    for message in [
        ControlS2C::InventorySync {
            hotbar: 8,
            slots: slots.clone(),
            carried: Some(stack),
        },
        ControlS2C::ContainerUpdated {
            generation: 42,
            slots,
            furnace,
        },
        ControlS2C::ContainerClosed { generation: 42 },
        ControlS2C::DropSpawned {
            server_tick: Tick(13),
            id: id_drop,
            stack,
            position: [1.; 3],
            velocity: [2.; 3],
        },
        ControlS2C::DropUpdated { id: id_drop, stack },
        ControlS2C::DropDespawned { id: id_drop },
    ] {
        roundtrip(message);
    }
    // Include every datagram boundary for a maximum-width identity and tick.
    let tick = Tick(u64::MAX);
    let header = DatagramS2C::drops_header_size(tick).expect("drop header");
    let pose = DropPose::builder()
        .id(id_drop)
        .position([1.; 3])
        .velocity([2.; 3])
        .build();
    for count in 0.. {
        let size = DatagramS2C::snapshot_frame_size(
            header,
            count,
            count * pose.wire_size().expect("pose"),
        )
        .expect("frame size");
        let packet = DatagramS2C::DropsSnapshot {
            server_tick: tick,
            drops: vec![pose; count],
        };
        if size > MAX_DATAGRAM_BYTES {
            assert!(matches!(
                encode_frame(&packet),
                Err(ProtocolError::FrameTooLarge)
            ));
            break;
        }
        assert_eq!(encode_frame(&packet).expect("frame").len(), size);
        roundtrip(packet);
    }
    for message in [
        ControlC2S::StartMining {
            cell,
            expected_state: 20,
            tool_slot: 2,
        },
        ControlC2S::CancelMining,
        ControlC2S::FinishMining {
            cell,
            expected_state: 20,
        },
        ControlC2S::PlaceBlock {
            target_cell: cell,
            face: 1,
            hit_point: [0.5; 3],
            look_dir: [0., 0., 1.],
            block_state: 7,
            sneaking: true,
        },
        ControlC2S::RequestColumns {
            epoch: ChunkEpoch(3),
            keys: vec![[0, 1], [-2, 3]],
        },
        ControlC2S::RequestChunkResync {
            epoch: ChunkEpoch(8),
            pos: cell,
        },
    ] {
        roundtrip(message);
    }
    roundtrip(ControlS2C::BlockActionAck {
        cell,
        accepted: true,
    });
    let input = PlayerInputFrame::builder()
        .seq(InputSeq(u32::MAX))
        .wish([-127, 127])
        .flags(FLAG_JUMP | FLAG_SPRINT)
        .yaw(0.5)
        .pitch(-0.25)
        .build();
    let batch = DatagramC2S::InputBatch {
        frames: vec![input; MAX_INPUT_BATCH_FRAMES],
    };
    assert!(encode_frame(&batch).unwrap().len() < MAX_DATAGRAM_BYTES / 4);
    roundtrip(batch);
    let oversized = DatagramC2S::InputBatch {
        frames: vec![input; MAX_INPUT_BATCH_FRAMES + 1],
    };
    assert!(matches!(
        encode_frame(&oversized),
        Err(ProtocolError::InputBatchTooLarge)
    ));
    // Bypass the validated encoder to exercise the receiving side of the same limit.
    let payload = postcard::to_allocvec(&Envelope {
        protocol_version: PROTOCOL_VERSION,
        payload: oversized,
    })
    .unwrap();
    let mut frame = (payload.len() as u32).to_le_bytes().to_vec();
    frame.extend_from_slice(&payload);
    assert!(matches!(
        decode_frame::<DatagramC2S>(&frame),
        Err(ProtocolError::InputBatchTooLarge)
    ));
    roundtrip(ControlS2C::Welcome {
        session_id: SessionId(91),
        world_name: "shore".into(),
        seed: -11,
        day_time: 90,
        advance_time: true,
        spawn: [1., 2., 3.],
        view_radius: 6,
        server_tick: Tick(1000),
        chunk_epoch: ChunkEpoch(2),
    });
    for reason in [
        RejectReason::ContentMismatch,
        RejectReason::DuplicatePlayerId,
        RejectReason::ServerFull,
        RejectReason::InvalidName,
        RejectReason::Other("closed".into()),
        RejectReason::ProtocolMismatch {
            server_version: 1,
            client_version: 2,
        },
    ] {
        roundtrip(ControlS2C::Reject { reason });
    }
    roundtrip(ControlS2C::PlayerJoined {
        player_id: id.clone(),
        display_name: "alice".into(),
        position: [1.; 3],
        yaw: 2.,
        pitch: 3.,
    });
    roundtrip(ControlS2C::PlayerLeft {
        player_id: id.clone(),
    });
    roundtrip(ControlS2C::UnloadColumns {
        epoch: ChunkEpoch(3),
        keys: vec![[-5, 10]],
    });
    roundtrip(ControlS2C::DayTimeSync {
        ticks: 1500,
        advance: false,
    });
    roundtrip(StreamS2C::ChunkSnapshot(
        ChunkSnapshot::builder()
            .epoch(ChunkEpoch(1))
            .pos([-2, 1, 0])
            .rev(80)
            .uncompressed_len(4)
            .payload(vec![1, 2])
            .build(),
    ));
    roundtrip(StreamS2C::ChunkDelta(
        ChunkDelta::builder()
            .epoch(ChunkEpoch(1))
            .pos([-2, 1, 0])
            .base_rev(80)
            .new_rev(81)
            .edits(vec![
                (700, voxel_chunk::CellEdit::Set(voxel_block::BlockId(256))),
                (701, voxel_chunk::CellEdit::RemoveOverlay),
                // Protocol 18 can also restore a cover without transmitting another water state.
                (
                    702,
                    voxel_chunk::CellEdit::SetOverlay(voxel_block::BlockId(
                        301,
                    )),
                ),
            ])
            .build(),
    ));
    roundtrip(DatagramS2C::WorldSnapshot {
        server_tick: Tick(50),
        players: vec![
            PlayerSnapshot::builder()
                .player_id(id)
                .last_acked_seq(InputSeq(98))
                .velocity([1., 2., 3.])
                .on_ground(true)
                .in_water(true)
                .position([1., 2., 3.])
                .yaw(1.)
                .pitch(0.5)
                .build(),
        ],
    });
}

/// Even a full window of storms with strikes fits one bounded control message.
#[test]
fn distant_weather_roundtrips_and_rejects_the_short_window_version() {
    use voxel_core::{
        Lightning, Weather, WeatherCell, WeatherGrid, WeatherKey, WeatherKind,
    };

    let key = WeatherKey {
        center: [-4, 5],
        start: WeatherKey::INTERVAL * 42,
    };
    let grid = WeatherGrid::gather(key, |p| WeatherCell {
        now: Weather::from(WeatherKind::Storm).into(),
        next: Weather::from(WeatherKind::Rain).into(),
        strike: Some(Lightning {
            tick: key.start + 5,
            point: (p * WeatherKey::SIZE).to_array(),
        }),
    });
    assert_eq!(grid.strikes().count(), 121);
    let message = ControlS2C::WeatherSync {
        server_tick: Tick(2345),
        grid: Box::new(grid),
    };
    let mut frame = encode_frame(&message).expect("weather frame");
    assert!(frame.len() <= MAX_CONTROL_FRAME_BYTES);
    assert_eq!(
        decode_frame::<ControlS2C>(&frame).expect("weather payload"),
        message
    );

    // A v15 client expects only 25 cells. Reject its envelope before reading the payload.
    *frame.get_mut(4).expect("one-byte protocol version") = 15;
    assert!(matches!(
        decode_frame::<ControlS2C>(&frame),
        Err(ProtocolError::VersionMismatch(15))
    ));
}

/// A future schema can be rejected before decoding the control payload.
#[test]
fn malformed_frames_fail_early() {
    // Exercise payload rejection with the current schema and version rejection with its successor.
    let current =
        u8::try_from(PROTOCOL_VERSION).expect("single-byte schema version");
    let future = current + 1;
    assert!(matches!(
        decode_frame::<ControlC2S>(&[2, 0, 0, 0, future, 255]),
        Err(ProtocolError::VersionMismatch(version)) if version == u32::from(future)
    ));
    for bytes in [
        &[1, 0, 0][..],
        &[1, 0, 0, 0],
        &[2, 0, 0, 0, current, 255],
        &[4, 0, 0, 0, current, 1, 0, 77],
    ] {
        decode_frame::<ControlC2S>(bytes).expect_err("malformed control frame");
    }
}

/// Oversize declarations fail even before a transport receives the rest of the frame.
fn check_limit<T: WireMessage>() {
    let prefix = (T::MAX_FRAME_BYTES as u32 - 3).to_le_bytes();
    assert!(matches!(
        decode_frame::<T>(&prefix),
        Err(ProtocolError::FrameTooLarge)
    ));
}

/// The prefix counts toward each channel budget, including at the exact boundary.
#[test]
fn channel_limits() {
    check_limit::<ControlC2S>();
    check_limit::<StreamS2C>();
    check_limit::<DatagramS2C>();
    // Four prefix bytes, a version, a variant and a three-byte string length.
    let reason = "x".repeat(MAX_CONTROL_FRAME_BYTES - 9);
    let exact = ControlC2S::Disconnect {
        reason: reason.clone(),
    };
    assert_eq!(encode_frame(&exact).unwrap().len(), MAX_CONTROL_FRAME_BYTES);
    roundtrip(exact);
    assert!(matches!(
        encode_frame(&ControlC2S::Disconnect {
            reason: reason + "x"
        }),
        Err(ProtocolError::FrameTooLarge)
    ));
}

/// Exact budgeting follows both sequence and tick varints up to the largest encodable roster.
#[test]
fn roster_budget_matches_wire_frames() {
    for tick in [Tick(127), Tick(128), Tick(u64::MAX)] {
        let header =
            DatagramS2C::roster_header_size(tick).expect("header size");
        let pose = PlayerSnapshot::builder()
            .player_id(PlayerId::local())
            .last_acked_seq(InputSeq(u32::MAX))
            .position([0.; 3])
            .yaw(0.)
            .pitch(0.)
            .build();
        let size = pose.wire_size().expect("entry size");
        for count in 0.. {
            let bytes =
                DatagramS2C::roster_frame_size(header, count, size * count)
                    .expect("frame size");
            let packet = DatagramS2C::WorldSnapshot {
                server_tick: tick,
                players: vec![pose.clone(); count],
            };
            if bytes > MAX_DATAGRAM_BYTES {
                assert!(matches!(
                    encode_frame(&packet),
                    Err(ProtocolError::FrameTooLarge)
                ));
                break;
            }
            assert_eq!(encode_frame(&packet).expect("frame").len(), bytes);
        }
    }
}

/// Even a completely occupied, emissive layer must fit a single ordered message.
#[test]
fn landmark_updates_are_bounded_and_allow_explicit_deletion() {
    use voxel_chunk::{LandmarkCell, LandmarkMask};
    let mask = LandmarkMask {
        bits: u8::MAX,
        state: voxel_block::BlockId(u16::MAX),
    };
    let cell = |index| LandmarkCell {
        index,
        solids: mask,
        lights: mask,
    };
    let message = |cells| ControlS2C::Landmark {
        epoch: ChunkEpoch(u64::MAX),
        pos: [-32, 9, 15],
        cells,
    };
    roundtrip(message((0..LandmarkCell::COUNT as u16).map(cell).collect()));
    roundtrip(message(Vec::new()));
    for invalid in [
        vec![cell(0), cell(0)],
        vec![cell(5), cell(1)],
        vec![cell(LandmarkCell::COUNT as u16)],
        vec![LandmarkCell::default()],
    ] {
        encode_frame(&message(invalid))
            .expect_err("invalid landmark mask or order");
    }
}

/// Freeze append-only enum numbering, every reliable variant and the largest pose envelope.
#[test]
fn wildlife_wire_round_trips_and_size_accounting() {
    use voxel_core::{AnimalAction, AnimalKind};
    let id = NetEntityId(u64::MAX);
    let tick = Tick(u64::MAX);
    let mut pose = AnimalPose::builder()
        .id(id)
        .position([-128.5, 4., 123.])
        // Maximum legal widths include the full terminal fall and both horizontal limits.
        .velocity([-1280, -15360, 1280])
        .yaw(u16::MAX)
        .action(AnimalAction::Idle)
        .started(tick)
        .build();
    roundtrip(ControlC2S::FeedAnimal {
        id,
        request_id: u64::MAX,
        slot: 8,
        item: u16::MAX,
    });
    for result in [
        FeedOutcome::Fed,
        FeedOutcome::Gone,
        FeedOutcome::OutOfReach,
        FeedOutcome::WrongFood,
        FeedOutcome::Busy,
        FeedOutcome::Full,
    ] {
        roundtrip(ControlS2C::FeedResult {
            id,
            request_id: 3,
            result,
        });
    }
    roundtrip(ControlS2C::AnimalAte { id, started: tick });
    roundtrip(ControlS2C::AnimalDespawned { id });
    for (code, kind) in AnimalKind::ALL.into_iter().enumerate() {
        assert_eq!(postcard::to_stdvec(&kind).unwrap(), [code as u8]);
        for feed_cooldown in [0, 120, 150] {
            roundtrip(ControlS2C::AnimalSpawned {
                server_tick: tick,
                kind,
                pose,
                feed_cooldown,
            });
        }
    }
    for (code, action) in [
        AnimalAction::Idle,
        AnimalAction::Walk,
        AnimalAction::Forage,
        AnimalAction::Flee,
        AnimalAction::Follow,
        AnimalAction::Eat,
        AnimalAction::Wade,
        AnimalAction::Recover,
    ]
    .into_iter()
    .enumerate()
    {
        pose.action = action;
        assert_eq!(postcard::to_stdvec(&action).unwrap(), [code as u8]);
        roundtrip(DatagramS2C::AnimalsSnapshot {
            server_tick: tick,
            animals: vec![pose],
        });
    }
    let animals = (0..24)
        .map(|i| {
            let mut p = pose;
            p.id.0 -= i;
            p
        })
        .collect();
    let batch = DatagramS2C::AnimalsSnapshot {
        server_tick: tick,
        animals,
    };
    let size = encode_frame(&batch).unwrap().len();
    // This complete codec assertion guards the one-datagram path as the schema evolves.
    assert_eq!(size, 1049);
    assert!(size <= MAX_DATAGRAM_BYTES && size * 10 <= 12 * 1024);
    println!("24 extreme poses: {size} bytes, {} B/s at 10 Hz", size * 10);
    roundtrip(batch);
}

/// Test the same semantic gate on both encoding and malicious direct envelope decoding.
#[test]
fn invalid_wildlife_frames_never_reach_simulation() {
    use voxel_core::AnimalAction;
    let reject = |payload: DatagramS2C| {
        assert!(matches!(
            encode_frame(&payload),
            Err(ProtocolError::InvalidAnimal)
        ));
        let bytes = postcard::to_stdvec(&Envelope {
            protocol_version: PROTOCOL_VERSION,
            payload,
        })
        .unwrap();
        let mut frame = (bytes.len() as u32).to_le_bytes().to_vec();
        frame.extend(bytes);
        assert!(matches!(
            decode_frame::<DatagramS2C>(&frame),
            Err(ProtocolError::InvalidAnimal)
        ));
    };
    let pose = AnimalPose::builder()
        .id(NetEntityId(1))
        .position([1., 2., 3.])
        .velocity([0; 3])
        .yaw(0)
        .action(AnimalAction::Walk)
        .started(Tick(3))
        .build();
    let batch = |animals| DatagramS2C::AnimalsSnapshot {
        server_tick: Tick(3),
        animals,
    };
    // Bypass encoding once to prove both halves of the codec reject invalid cooldowns.
    for feed_cooldown in [151, u16::MAX] {
        let payload = ControlS2C::AnimalSpawned {
            server_tick: Tick(3),
            kind: voxel_core::AnimalKind::Sailbuck,
            pose,
            feed_cooldown,
        };
        assert!(matches!(
            encode_frame(&payload),
            Err(ProtocolError::InvalidAnimal)
        ));
        let bytes = postcard::to_stdvec(&Envelope {
            protocol_version: PROTOCOL_VERSION,
            payload,
        })
        .unwrap();
        let mut frame = (bytes.len() as u32).to_le_bytes().to_vec();
        frame.extend(bytes);
        assert!(matches!(
            decode_frame::<ControlS2C>(&frame),
            Err(ProtocolError::InvalidAnimal)
        ));
    }
    for animals in [vec![], vec![pose; 25], vec![pose; 2]] {
        reject(batch(animals));
    }
    for position in [
        [f32::NAN, 0., 0.],
        [0., f32::INFINITY, 0.],
        [0., 3584., 0.],
        [0., -129., 0.],
        [f32::MAX, 0., 0.],
    ] {
        let mut p = pose;
        p.position = position;
        reject(batch(vec![p]));
    }
    let mut p = pose;
    p.started = Tick(4);
    reject(batch(vec![p]));
    p = pose;
    p.id = NetEntityId(0);
    reject(batch(vec![p]));
    p = pose;
    p.velocity = [i16::MIN, 0, 0];
    reject(batch(vec![p]));
    for (id, request_id, slot, item) in
        [(0, 1, 0, 1), (1, 0, 0, 1), (1, 1, 9, 1), (1, 1, 0, 0)]
    {
        assert!(matches!(
            encode_frame(&ControlC2S::FeedAnimal {
                id: NetEntityId(id),
                request_id,
                slot,
                item
            }),
            Err(ProtocolError::InvalidAnimal)
        ));
    }
    postcard::from_bytes::<AnimalAction>(&[8]).expect_err("unknown action");
    postcard::from_bytes::<voxel_core::AnimalKind>(&[3])
        .expect_err("unknown species");
}
