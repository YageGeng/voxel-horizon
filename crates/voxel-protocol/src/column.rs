//! One horizontal terrain key, with compact vertical runs and independently decodable frames.
use crate::{
    ChunkEpoch, ChunkSnapshot, MAX_STREAM_FRAME_BYTES, ProtocolError, StreamS2C,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use typed_builder::TypedBuilder;
use voxel_block::BlockId;
use voxel_chunk::{Chunk, ChunkPos, SkyScan};

/// Limit outstanding terrain demand independently of the byte budget for control frames.
pub const MAX_COLUMN_REQUESTS: usize = 12;
/// Bound the number of vertical layers a single eviction can touch on the client.
pub const MAX_COLUMN_UNLOADS: usize = 32;

/// In-process terrain and the output of remote decoding share the same installation path.
#[derive(Clone, Debug, PartialEq, Eq, TypedBuilder)]
pub struct ColumnData {
    pub key: [i32; 2],
    pub start: i32,
    pub layers: Vec<(u64, Arc<Chunk>)>,
    /// Present on the initial fragment. Subsequent fragments must not clear the tile.
    #[builder(default)]
    pub biomes: Option<Arc<voxel_chunk::BiomeTile>>,
}

/// A contiguous range within one column. Most columns fit a single packet.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TypedBuilder)]
pub struct ColumnSnapshot {
    pub epoch: ChunkEpoch,
    /// Connection-local identity assigned by the ordered OpenColumn control.
    #[builder(default)]
    pub subscription: u64,
    pub key: [i32; 2],
    pub start: i32,
    pub sections: Vec<ColumnSection>,
    /// Compressed independently so a stack with 116 layers pays for the tile only once.
    #[builder(default)]
    pub biomes: Option<crate::PackedBiomes>,
}

/// A uniform run must have both a common block state and a common revision.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ColumnSection {
    Uniform { len: u8, id: u16, rev: u64 },
    Mixed(ChunkSnapshot),
}

impl ColumnData {
    /// Group consecutive uniform layers and keep the existing lossless codec for other layers.
    pub fn encode(
        &self,
        epoch: ChunkEpoch,
    ) -> Result<Vec<StreamS2C>, ProtocolError> {
        self.encode_for(epoch, 0)
    }

    /// Keep the subscription on every fragment so out-of-order streams cannot revive an old stack.
    pub fn encode_for(
        &self,
        epoch: ChunkEpoch,
        subscription: u64,
    ) -> Result<Vec<StreamS2C>, ProtocolError> {
        if self.layers.is_empty()
            || self.layers.len() > SkyScan::LAYERS
            || self.start < ChunkPos::MIN_Y
            || self.start > ChunkPos::MAX_Y - self.layers.len() as i32
        {
            return Err(ProtocolError::InvalidChunk("invalid column span"));
        }
        let biomes = self
            .biomes
            .as_deref()
            .map(crate::PackedBiomes::try_from)
            .transpose()?;
        let extra = biomes
            .as_ref()
            .map_or(Ok(0), crate::PackedBiomes::encoded_size)?;
        let mut frames = Vec::new();
        let mut packet = ColumnSnapshot::builder()
            .epoch(epoch)
            .subscription(subscription)
            .key(self.key)
            .start(self.start)
            .biomes(biomes)
            .sections(Vec::new())
            .build();
        // Reserve more than the maximum postcard envelope and per-section varint metadata.
        let mut size = 64 + extra;
        for (y, (rev, chunk)) in (self.start..).zip(&self.layers) {
            let section = if let Some(state) = chunk.uniform() {
                if let Some(ColumnSection::Uniform {
                    len,
                    id,
                    rev: previous,
                }) = packet.sections.last_mut()
                    && state.0 == *id
                    && rev == previous
                    && *len < u8::MAX
                {
                    *len += 1;
                    continue;
                }
                ColumnSection::Uniform {
                    len: 1,
                    id: state.0,
                    rev: *rev,
                }
            } else {
                let [x, z] = self.key;
                ColumnSection::Mixed(ChunkSnapshot::encode(
                    epoch,
                    [x, y, z],
                    *rev,
                    chunk,
                )?)
            };
            let cost = 64
                + match &section {
                    ColumnSection::Mixed(s) => s.payload.len(),
                    ColumnSection::Uniform { .. } => 0,
                };
            if size + cost > MAX_STREAM_FRAME_BYTES {
                frames.push(StreamS2C::Column(packet));
                packet = ColumnSnapshot::builder()
                    .epoch(epoch)
                    .subscription(subscription)
                    .key(self.key)
                    .start(y)
                    .sections(Vec::new())
                    .build();
                size = 64;
            }
            packet.sections.push(section);
            size += cost;
        }
        frames.push(StreamS2C::Column(packet));
        Ok(frames)
    }
}

impl ColumnSnapshot {
    /// Reject invalid coordinates, mismatched embedded snapshots and oversized runs before allocation.
    pub(crate) fn validate(&self) -> Result<(), ProtocolError> {
        use ProtocolError::InvalidChunk;
        if let Some(biomes) = &self.biomes {
            biomes.encoded_size()?;
        }
        let [x, z] = self.key;
        let range = i32::MIN / Chunk::SIZE..=i32::MAX / Chunk::SIZE;
        if !range.contains(&x)
            || !range.contains(&z)
            || !(ChunkPos::MIN_Y..ChunkPos::MAX_Y).contains(&self.start)
            || self.sections.is_empty()
            || self.sections.len() > SkyScan::LAYERS
        {
            return Err(InvalidChunk("invalid column bounds"));
        }
        let mut y = self.start;
        for section in &self.sections {
            y += match section {
                ColumnSection::Uniform { len, .. } if *len > 0 => {
                    i32::from(*len)
                },
                ColumnSection::Mixed(s)
                    if s.epoch == self.epoch && s.pos == [x, y, z] =>
                {
                    1
                },
                _ => return Err(InvalidChunk("inconsistent column section")),
            };
            if y > ChunkPos::MAX_Y {
                return Err(InvalidChunk("column exceeds world height"));
            }
        }
        Ok(())
    }

    /// Decode the whole range on one worker. Identical layers reuse the same immutable allocation.
    pub fn decode(
        &self,
        max_block_id: u16,
    ) -> Result<ColumnData, ProtocolError> {
        self.validate()?;
        let mut layers = Vec::with_capacity(SkyScan::LAYERS);
        for section in &self.sections {
            match section {
                ColumnSection::Uniform { len, id, rev } => {
                    if *id > max_block_id {
                        return Err(ProtocolError::InvalidChunk(
                            "unknown uniform block",
                        ));
                    }
                    let chunk = Arc::new(Chunk::Uniform(BlockId(*id)));
                    layers
                        .extend((0..*len).map(|_| (*rev, Arc::clone(&chunk))));
                },
                ColumnSection::Mixed(s) => {
                    layers.push((s.rev, Arc::new(s.decode(max_block_id)?)))
                },
            }
        }
        let biomes = self
            .biomes
            .as_ref()
            .map(|data| data.decode().map(Arc::new))
            .transpose()?;
        Ok(ColumnData::builder()
            .key(self.key)
            .start(self.start)
            .layers(layers)
            .biomes(biomes)
            .build())
    }
}
