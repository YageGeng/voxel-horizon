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

/// Exercises every v2 message and rejection reason.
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
        ControlC2S::StartKnapping,
        ControlC2S::ChooseKnappingRecipe { recipe: 42 },
        ControlC2S::KnapStrike { cell: [7, 3] },
        ControlC2S::CancelKnapping,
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
        ControlS2C::KnappingSync {
            active: true,
            material: Some(3),
            recipe: Some(42),
            cells: 1 << 99,
            remaining: 12,
        },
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
