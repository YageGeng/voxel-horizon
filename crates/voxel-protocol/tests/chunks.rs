//! Palette boundaries, compressed size and hostile snapshot validation.

use flate2::{Compression, write::ZlibEncoder};
use std::io::Write;
use voxel_block::BlockId;
use voxel_chunk::{Chunk, LocalPos};
use voxel_protocol::*;

/// Builds compressed wire fixtures independently of the chunk encoder.
fn snapshot(raw: &[u8]) -> ChunkSnapshot {
    let mut zlib = ZlibEncoder::new(Vec::new(), Compression::fast());
    zlib.write_all(raw).expect("compress fixture");
    ChunkSnapshot::builder()
        .epoch(ChunkEpoch(3))
        .pos([1, -1, 2])
        .rev(8)
        .uncompressed_len(raw.len() as u32)
        .payload(zlib.finish().expect("finish fixture"))
        .build()
}

/// Exercises exact width transitions, maximum palette size and dense storage order.
#[test]
fn palette_width_and_compression() {
    for count in [1, 2, 256, 257, Chunk::VOLUME] {
        let chunk = Chunk::from_fn(|p| BlockId((p.index() % count) as u16));
        let encoded =
            ChunkSnapshot::encode(ChunkEpoch(5), [-1, 2, -3], 15, &chunk)
                .unwrap();
        let width = match count {
            1 => 0,
            2..=256 => 1,
            _ => 2,
        };
        assert_eq!(
            encoded.uncompressed_len as usize,
            2 + 2 * count + Chunk::VOLUME * width
        );
        assert_eq!(
            (encoded.epoch, encoded.pos, encoded.rev),
            (ChunkEpoch(5), [-1, 2, -3], 15)
        );
        if count <= 257 {
            assert!(encoded.payload.len() < Chunk::VOLUME / 4);
        }
        assert_eq!(encoded.decode((count - 1) as u16).unwrap(), chunk);
    }
}

/// Rejects bad palette lengths, unknown block IDs, and out-of-range narrow or wide slots.
#[test]
fn rejects_invalid_palette_or_cells() {
    for raw in [
        &[][..],
        &[0, 0],
        &[1, 0, 42, 0],
        &[1, 0, 0, 0, 7],
        &[2, 0, 0, 0],
    ] {
        assert!(matches!(
            snapshot(raw).decode(41),
            Err(ProtocolError::InvalidChunk(_))
        ));
    }
    for count in [2u16, 257] {
        let width = if count == 2 { 1 } else { 2 };
        let mut raw = count.to_le_bytes().to_vec();
        raw.extend((0..count).flat_map(u16::to_le_bytes));
        raw.resize(raw.len() + width * Chunk::VOLUME, 0);
        *raw.last_mut().unwrap() = 255;
        assert!(matches!(
            snapshot(&raw).decode(u16::MAX),
            Err(ProtocolError::InvalidChunk(_))
        ));
    }
}

/// Rejects forged declarations, excess output, incomplete checksums and appended members.
#[test]
fn rejects_invalid_zlib_or_expansion() {
    let mut bomb = snapshot(&vec![0; MAX_UNCOMPRESSED_CHUNK_BYTES * 3]);
    assert!(matches!(
        bomb.decode(0),
        Err(ProtocolError::InvalidChunk(_))
    ));
    bomb.uncompressed_len = MAX_UNCOMPRESSED_CHUNK_BYTES as u32;
    assert!(matches!(
        bomb.decode(0),
        Err(ProtocolError::InvalidChunk(_))
    ));
    let mut baseline = snapshot(&[1, 0, 0, 0]);
    assert_eq!(baseline.decode(0).unwrap(), Chunk::Uniform(BlockId::AIR));
    baseline.payload.push(0);
    assert!(matches!(
        baseline.decode(0),
        Err(ProtocolError::InvalidChunk(_))
    ));
    baseline.payload.truncate(baseline.payload.len() - 2);
    assert!(matches!(
        baseline.decode(0),
        Err(ProtocolError::Compression(_))
    ));
}

/// An appearance plane round-trips over a uniform baseline. One edit only clears its own decoration.
#[test]
fn aquatic_sprites_follow_baselines_and_edits() {
    let values = [(1, 82), (2, 15)]
        .map(|(index, id)| (LocalPos::from_index(index).unwrap(), BlockId(id)));
    let chunk =
        Chunk::Uniform(BlockId(2)).with_overlays(values.into_iter().collect());
    let snapshot = ChunkSnapshot::encode(ChunkEpoch(5), [0; 3], 7, &chunk)
        .expect("encode");
    snapshot.decode(81).expect_err("out-of-range underwater ID");
    let mut received = snapshot.decode(82).expect("decode");
    assert_eq!(received, chunk);
    received.set(LocalPos::from_index(1).unwrap(), BlockId::AIR);
    let decoded = received.visuals().expect("visuals");
    let pos = LocalPos::from_index(1).unwrap();
    assert_eq!(decoded.at(pos), None);
    assert_eq!(
        decoded.at(LocalPos::from_index(2).unwrap()),
        Some(BlockId(15))
    );
    assert_eq!(chunk.visuals().unwrap().at(pos), Some(BlockId(82)));
}

/// A full sky, decorated water and a revision boundary round-trip in a single frame.
#[test]
fn columns_compress_plain_runs_without_losing_appearances_or_revisions() {
    use std::sync::Arc;
    use voxel_chunk::{ChunkPos, SkyScan};
    let mut layers =
        vec![(0, Arc::new(Chunk::Uniform(BlockId::AIR))); SkyScan::LAYERS];
    layers[1].0 = 7;
    layers[2] = (
        1,
        Arc::new(
            Chunk::Uniform(BlockId(2)).with_overlays(
                (0..Chunk::VOLUME)
                    .map(|i| (LocalPos::from_index(i).unwrap(), BlockId(1)))
                    .collect(),
            ),
        ),
    );
    let data = ColumnData::builder()
        .key([-4, 6])
        .start(ChunkPos::MIN_Y)
        .layers(layers)
        .build();
    let packets = data.encode(ChunkEpoch(17)).expect("encode");
    assert_eq!(packets.len(), 1);
    let StreamS2C::Column(packet) = &packets[0] else {
        panic!("expected column")
    };
    assert_eq!(packet.sections.len(), 4);
    let frame = encode_frame(&packets[0]).unwrap();
    let StreamS2C::Column(wire) = decode_frame(&frame).unwrap() else {
        unreachable!()
    };
    assert_eq!(wire.decode(2).unwrap(), data);
    wire.decode(1).expect_err("unknown states");
}

/// Invalid or overflowing runs never expand outside one column.
#[test]
fn bounds_column_runs_and_requests() {
    use voxel_chunk::ChunkPos;
    for (start, len) in
        [(0, 0), (ChunkPos::MAX_Y - 1, 2), (i32::MAX, 1), (0, 255)]
    {
        let msg = StreamS2C::Column(
            ColumnSnapshot::builder()
                .key([1, 1])
                .epoch(ChunkEpoch(1))
                .start(start)
                .sections(vec![ColumnSection::Uniform { len, id: 0, rev: 0 }])
                .build(),
        );
        encode_frame(&msg).expect_err("invalid layer span");
    }
    for n in [0, MAX_COLUMN_REQUESTS + 1] {
        encode_frame(&ControlC2S::RequestColumns {
            epoch: ChunkEpoch(1),
            keys: vec![[0, 0]; n],
        })
        .expect_err("unbounded request");
    }
}

/// Incompressible terrain may span several streams, each independently bounded and decodable.
#[test]
fn dense_columns_split_at_the_frame_limit_and_keep_coordinates() {
    use std::sync::Arc;
    use voxel_chunk::ChunkPos;
    // Incompressible underwater sprite IDs exercise the same bounded split path
    // without inventing a separate per-cell color payload.
    let mut seed = 53_u32;
    let visuals = (0..Chunk::VOLUME).map(|index| {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        (
            LocalPos::from_index(index).unwrap(),
            BlockId((seed as u16).max(1)),
        )
    });
    let chunk =
        Arc::new(Chunk::Uniform(BlockId(4)).with_overlays(visuals.collect()));
    // A tall split stack should pay exactly once for its horizontal biome grid.
    let tile = Arc::new(voxel_chunk::BiomeTile {
        cells: std::array::from_fn(|i| {
            voxel_chunk::Biome::ALL[i % voxel_chunk::Biome::ALL.len()]
        }),
    });
    let column = ColumnData::builder()
        .biomes(Some(Arc::clone(&tile)))
        .key([-149, 58])
        .start(ChunkPos::MIN_Y)
        .layers(vec![(4, chunk); 22])
        .build();
    let packets = column.encode(ChunkEpoch(4)).unwrap();
    assert!(packets.len() > 1);
    let mut received = Vec::new();
    for frame in packets {
        assert!(encode_frame(&frame).unwrap().len() <= MAX_STREAM_FRAME_BYTES);
        let StreamS2C::Column(packet) = frame else {
            unreachable!()
        };
        assert_eq!(
            packet.start,
            ChunkPos::MIN_Y + i32::try_from(received.len()).unwrap()
        );
        assert_eq!(packet.key, column.key);
        let decoded = packet.decode(u16::MAX).unwrap();
        if received.is_empty() {
            assert_eq!(decoded.biomes.as_ref(), Some(&tile));
        } else {
            assert!(decoded.biomes.is_none());
        }
        received.extend(decoded.layers);
        let mut invalid = packet;
        invalid.key[0] += 1;
        invalid
            .decode(u16::MAX)
            .expect_err("mismatched coordinates");
    }
    assert_eq!(received, column.layers);
}

/// Only the count, marker and occupied slot cross the wire. A repeated water write
/// is a no-op until an explicit removal arrives.
#[test]
fn one_plant_costs_eight_bytes_and_survives_no_op_writes() {
    use voxel_chunk::{CellEdit, LocalPos};
    let water = BlockId(2);
    let pos = LocalPos::from_index(157).unwrap();
    let chunk = Chunk::Uniform(water);
    let encode =
        |c: &Chunk| ChunkSnapshot::encode(ChunkEpoch(1), [0; 3], 0, c).unwrap();
    let plain = encode(&chunk);
    let overlay =
        chunk.with_overlays([(pos, BlockId(3))].into_iter().collect());
    let packet = encode(&overlay);
    assert_eq!(packet.uncompressed_len, plain.uncompressed_len + 8);
    let mut decoded = packet.decode(3).unwrap();
    decoded.apply_edit(pos, CellEdit::Set(water));
    assert_eq!(decoded.visuals().unwrap().at(pos), Some(BlockId(3)));
    decoded.apply_edit(pos, CellEdit::RemoveOverlay);
    assert!(decoded.visuals().is_none());
    assert_eq!(decoded.get(pos), water);
    // Replanting a uniform or previously cleared cell must reproduce the same wire snapshot.
    for mut host in [decoded, Chunk::Uniform(water)] {
        for _ in 0..2 {
            assert_eq!(
                host.apply_edit(pos, CellEdit::SetOverlay(BlockId(3))),
                water
            );
            assert_eq!(host.visuals().unwrap().entries().len(), 1);
            assert_eq!(encode(&host).decode(3).unwrap(), overlay);
        }
        let old = host.clone();
        host.apply_edit(pos, CellEdit::RemoveOverlay);
        assert!(host.visuals().is_none());
        assert_eq!(old.visuals().unwrap().at(pos), Some(BlockId(3)));
    }
}
