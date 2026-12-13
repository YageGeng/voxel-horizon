//! Revisioned chunk messages and the version-one zlib palette format.

use crate::{ChunkEpoch, MAX_STREAM_FRAME_BYTES, ProtocolError};
use flate2::{Compression, bufread::ZlibDecoder, write::ZlibEncoder};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    io::{Read, Write},
};
use typed_builder::TypedBuilder;
use voxel_block::BlockId;
use voxel_chunk::{Chunk, VisualStorage};

/// Two palette headers and an overlay count plus at most four bytes per overlay.
pub const MAX_UNCOMPRESSED_CHUNK_BYTES: usize = 6 + 8 * Chunk::VOLUME;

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
        let mut palette = Vec::new();
        let mut indices = Vec::new();
        if let Some(id) = chunk.uniform() {
            palette.push(id);
        } else {
            let mut slots = HashMap::with_capacity(64);
            let mut last: Option<(BlockId, u16)> = None;
            indices.reserve_exact(Chunk::VOLUME);
            chunk.for_each_matching(
                |_| true,
                |_, id| {
                    // Contiguous terrain often repeats the preceding palette slot.
                    if let Some((previous, slot)) = last
                        && previous == id
                    {
                        indices.push(slot);
                        return;
                    }
                    let slot = slots.entry(id).or_insert_with(|| {
                        // A chunk has only 32^3 cells, so every palette slot fits u16.
                        let slot = palette.len() as u16;
                        palette.push(id);
                        slot
                    });
                    last = Some((id, *slot));
                    indices.push(*slot);
                },
            );
        }
        // Uniform palettes omit the index array entirely.
        let width = match palette.len() {
            1 => 0,
            2..=256 => 1,
            _ => 2,
        };
        let mut raw =
            Vec::with_capacity(2 + palette.len() * 2 + indices.len() * width);
        // Zero introduces the optional sparse list before the block palette.
        if let Some(visuals) = chunk.visuals() {
            raw.extend_from_slice(&0u16.to_le_bytes());
            visuals.encode(&mut raw);
        }
        raw.extend_from_slice(&(palette.len() as u16).to_le_bytes());
        for id in &palette {
            raw.extend_from_slice(&id.0.to_le_bytes());
        }
        match palette.len() {
            1 => {},
            2..=256 => raw.extend(indices.into_iter().map(|slot| slot as u8)),
            _ => raw.extend(indices.into_iter().flat_map(u16::to_le_bytes)),
        }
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
                    (id != 0 && id <= max_block_id).then_some(BlockId(id))
                })
                .map_err(InvalidChunk)?,
            )
        } else {
            None
        };
        let with_visuals = |chunk: Chunk| match visuals {
            Some(values) => chunk.with_overlays(values),
            None => chunk,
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
        if let [only] = palette.as_slice() {
            return if cells.is_empty() {
                Ok(with_visuals(Chunk::Uniform(*only)))
            } else {
                Err(InvalidChunk("uniform chunk contains cells"))
            };
        }
        let width = if count <= 256 { 1 } else { 2 };
        if cells.len() != Chunk::VOLUME * width {
            return Err(InvalidChunk("incorrect cell count"));
        }
        let mut decoded = Box::new([BlockId::AIR; Chunk::VOLUME]);
        for (target, bytes) in decoded.iter_mut().zip(cells.chunks_exact(width))
        {
            let slot = match *bytes {
                [lo] => u16::from(lo),
                [lo, hi] => u16::from_le_bytes([lo, hi]),
                _ => return Err(InvalidChunk("invalid cell width")),
            };
            *target = *palette
                .get(usize::from(slot))
                .ok_or(InvalidChunk("invalid palette slot"))?;
        }
        Ok(with_visuals(Chunk::from(decoded)))
    }
}
