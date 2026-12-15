//! Revisioned chunk messages and the version-one zlib palette format.

use crate::{ChunkEpoch, MAX_STREAM_FRAME_BYTES, ProtocolError};
use flate2::{Compression, bufread::ZlibDecoder, write::ZlibEncoder};
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use typed_builder::TypedBuilder;
use voxel_block::BlockId;
use voxel_chunk::{Chunk, PaletteSnapshot, VisualStorage};

/// Two palette headers and an overlay count plus at most four bytes per overlay.
pub const MAX_UNCOMPRESSED_CHUNK_BYTES: usize = 6 + 8 * Chunk::VOLUME;

/// Maximum queued revision suffix on both sides of a baseline transfer.
/// The next revision requests a full snapshot instead of unbounded buffering.
pub const MAX_PENDING_DELTAS: usize = 128;

/// Baseline for one chunk in a particular subscription.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TypedBuilder)]
pub struct ChunkSnapshot {
    pub epoch: ChunkEpoch,
    /// Connection-local identity assigned by the ordered OpenColumn control.
    #[builder(default)]
    pub subscription: u64,
    pub pos: [i32; 3],
    pub rev: u64,
    pub uncompressed_len: u32,
    pub payload: Vec<u8>,
}

/// Changes relative to an installed baseline, in local cell index order of application.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TypedBuilder)]
pub struct ChunkDelta {
    pub epoch: ChunkEpoch,
    /// Connection-local identity assigned by the ordered OpenColumn control.
    #[builder(default)]
    pub subscription: u64,
    pub pos: [i32; 3],
    pub base_rev: u64,
    pub new_rev: u64,
    /// Indexed operations preserve the difference between state and overlay edits.
    pub edits: Vec<(u16, voxel_chunk::CellEdit)>,
}

impl ChunkSnapshot {
    /// Assigns palette slots in first-cell order, then compresses the palette and indices.
    pub fn encode(
        epoch: ChunkEpoch,
        pos: [i32; 3],
        rev: u64,
        chunk: &Chunk,
    ) -> Result<Self, ProtocolError> {
        let snapshot = PaletteSnapshot::from(chunk);
        let palette = snapshot.states();
        let overlays = chunk.visuals().map_or(0, |v| 4 + 4 * v.entries().len());
        let mut raw = Vec::with_capacity(
            2 + palette.len() * 2 + overlays + snapshot.cell_bytes(),
        );
        // Zero introduces the optional sparse list before the block palette.
        if let Some(visuals) = chunk.visuals() {
            raw.extend_from_slice(&0u16.to_le_bytes());
            visuals.encode(&mut raw);
        }
        raw.extend_from_slice(&(palette.len() as u16).to_le_bytes());
        for id in palette {
            raw.extend_from_slice(&id.0.to_le_bytes());
        }
        snapshot.write_cells(&mut raw);
        let mut compressor = ZlibEncoder::new(Vec::new(), Compression::fast());
        compressor.write_all(&raw)?;
        Ok(Self::builder()
            .epoch(epoch)
            .pos(pos)
            .rev(rev)
            .uncompressed_len(raw.len() as u32)
            .payload(compressor.finish()?)
            .build())
    }

    /// Inflates exactly one bounded zlib member and validates every state and slot.
    pub fn decode(&self, max_block_id: u16) -> Result<Chunk, ProtocolError> {
        use ProtocolError::InvalidChunk;
        let expected = self.uncompressed_len as usize;
        if expected > MAX_UNCOMPRESSED_CHUNK_BYTES
            || self.payload.len() > MAX_STREAM_FRAME_BYTES
        {
            return Err(InvalidChunk("snapshot exceeds byte limit"));
        }
        let mut inflater = ZlibDecoder::new(self.payload.as_slice());
        let mut raw = Vec::with_capacity(expected);
        // One extra byte distinguishes extra output from a stream ending exactly at the limit.
        inflater
            .by_ref()
            .take(expected as u64 + 1)
            .read_to_end(&mut raw)?;
        if raw.len() != expected || !inflater.into_inner().is_empty() {
            return Err(InvalidChunk("incorrect length or trailing zlib data"));
        }
        // Decode only occupied indices and validate the entire list before use.
        let mut raw = raw.as_slice();
        let visuals = if let Some(rest) = raw.strip_prefix(&[0, 0]) {
            raw = rest;
            Some(
                VisualStorage::decode(&mut raw, |id| {
                    (id <= max_block_id).then_some(BlockId(id))
                })
                .map_err(InvalidChunk)?,
            )
        } else {
            None
        };
        let (count, body) = raw
            .split_first_chunk::<2>()
            .ok_or(InvalidChunk("missing palette count"))?;
        let count = u16::from_le_bytes(*count) as usize;
        if !(1..=Chunk::VOLUME).contains(&count) {
            return Err(InvalidChunk("invalid palette count"));
        }
        let (ids, cells) = body
            .split_at_checked(count * 2)
            .ok_or(InvalidChunk("truncated palette"))?;
        let mut palette = Vec::with_capacity(count);
        for &[lo, hi] in ids.as_chunks::<2>().0 {
            let id = u16::from_le_bytes([lo, hi]);
            if id > max_block_id {
                return Err(InvalidChunk("unknown block ID"));
            }
            palette.push(BlockId(id));
        }
        let chunk =
            Chunk::decode_palette(&palette, cells).map_err(InvalidChunk)?;
        Ok(match visuals {
            Some(values) => chunk.with_overlays(values),
            None => chunk,
        })
    }
}
