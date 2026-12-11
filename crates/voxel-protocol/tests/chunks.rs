//! Palette boundaries, compressed size and hostile snapshot validation.

use flate2::{Compression, write::ZlibEncoder};
use std::io::Write;
use voxel_block::BlockId;
use voxel_chunk::Chunk;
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
