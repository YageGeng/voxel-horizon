//! Length-prefixed postcard envelopes with channel-specific budgets.

use crate::{
    ControlC2S, ControlS2C, DatagramC2S, DatagramS2C, PROTOCOL_VERSION,
    StreamS2C,
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

/// Largest complete reliable control frame, including its four-byte prefix.
pub const MAX_CONTROL_FRAME_BYTES: usize = 64 * 1024;
/// Largest complete independent stream frame, including its prefix.
pub const MAX_STREAM_FRAME_BYTES: usize = 1024 * 1024;
/// Conservative application datagram budget, including its prefix.
pub const MAX_DATAGRAM_BYTES: usize = 1200;

/// The version precedes the payload so unsupported schemas can be rejected early.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct Envelope<T> {
    pub protocol_version: u32,
    pub payload: T,
}

/// Associates a message direction and channel with its complete frame limit.
pub trait WireMessage: Serialize + DeserializeOwned {
    /// Checks channel-specific semantic limits before sending or accepting a message.
    fn validate(&self) -> Result<(), ProtocolError> {
        Ok(())
    }

    const MAX_FRAME_BYTES: usize;
}

impl WireMessage for ControlC2S {
    const MAX_FRAME_BYTES: usize = MAX_CONTROL_FRAME_BYTES;

    /// A request batch cannot expand into an unbounded amount of server work.
    fn validate(&self) -> Result<(), ProtocolError> {
        // Both local and QUIC endpoints run this validation before dispatch.
        if let Self::FeedAnimal {
            id,
            request_id,
            slot,
            item,
        } = self
            && (id.0 == 0 || *request_id == 0 || *slot >= 9 || *item == 0)
        {
            return Err(ProtocolError::InvalidAnimal);
        }
        if let Self::RequestColumns { keys, .. } = self
            && !(1..=crate::MAX_COLUMN_REQUESTS).contains(&keys.len())
        {
            return Err(ProtocolError::InvalidChunk("invalid request count"));
        }
        Ok(())
    }
}
impl WireMessage for ControlS2C {
    /// Do not expand a tiny malformed control frame into unbounded entity removals.
    fn validate(&self) -> Result<(), ProtocolError> {
        // Keep reliable baselines subject to the same geometry and time limits as lossy poses.
        match self {
            Self::AnimalSpawned {
                server_tick,
                kind,
                pose,
                feed_cooldown,
            } => {
                pose.validate(*server_tick)?;
                // Late observers must never accept a cooldown longer than a complete meal cycle.
                if *feed_cooldown > voxel_core::AnimalAction::FEED_COOLDOWN {
                    return Err(ProtocolError::InvalidAnimal);
                }
                if pose.action == voxel_core::AnimalAction::Wade
                    && *kind != voxel_core::AnimalKind::Reedheron
                {
                    return Err(ProtocolError::InvalidAnimal);
                }
            },
            Self::FeedResult { id, request_id, .. }
                if id.0 == 0 || *request_id == 0 =>
            {
                return Err(ProtocolError::InvalidAnimal);
            },
            Self::AnimalAte { id, .. } | Self::AnimalDespawned { id }
                if id.0 == 0 =>
            {
                return Err(ProtocolError::InvalidAnimal);
            },
            _ => {},
        }
        if let Self::UnloadColumns { keys, .. } = self
            && (keys.is_empty() || keys.len() > crate::MAX_COLUMN_UNLOADS)
        {
            return Err(ProtocolError::InvalidChunk("invalid eviction count"));
        }
        // Bound the number of coarse cubes before expanding them into mesh geometry.
        if let Self::Landmark { pos, cells, .. } = self
            && (!voxel_chunk::ChunkPos((*pos).into()).in_world()
                || !voxel_chunk::LandmarkCell::valid_slice(cells))
        {
            return Err(ProtocolError::InvalidChunk("invalid landmark"));
        }
        // Each key needs at least one non-offhand slot. The negotiated registry
        // tightens this upper bound on the client, before any line is displayed.
        if let Self::PickupReceipt { entries, .. } = self {
            const SLOTS: usize = voxel_inventory::OFFHAND;
            if !(1..=SLOTS).contains(&entries.len()) {
                return Err(ProtocolError::InvalidPickup);
            }
            let mut total = 0;
            for (index, line) in entries.iter().enumerate() {
                total += usize::from(line.count);
                if line.item == 0
                    || line.count == 0
                    || total > SLOTS * usize::from(u8::MAX)
                    // The small fixed limit makes an allocation-free scan sufficient.
                    || entries.iter().take(index).any(|old| {
                        (old.item, old.durability) == (line.item, line.durability)
                    })
                {
                    return Err(ProtocolError::InvalidPickup);
                }
            }
        }
        Ok(())
    }

    const MAX_FRAME_BYTES: usize = MAX_CONTROL_FRAME_BYTES;
}
impl WireMessage for StreamS2C {
    /// Rejects empty, oversized and out-of-range slices before transfer state is allocated.
    fn validate(&self) -> Result<(), ProtocolError> {
        // Validate the embedded layer positions before allocating decoder tasks.
        if let Self::Column(column) = self {
            return column.validate();
        }
        if let Self::YsmPackChunk {
            offset,
            total_len,
            data,
            ..
        } = self
            && (data.is_empty()
                || data.len() > crate::MAX_YSM_CHUNK_BYTES
                || *total_len as usize > crate::MAX_YSM_PACK_BYTES
                || offset
                    .checked_add(data.len() as u32)
                    .is_none_or(|end| end > *total_len))
        {
            return Err(ProtocolError::InvalidChunk("invalid YSM pack range"));
        }
        Ok(())
    }

    const MAX_FRAME_BYTES: usize = MAX_STREAM_FRAME_BYTES;
}
impl WireMessage for DatagramC2S {
    /// Enforces the redundant input window even when more frames fit the byte budget.
    fn validate(&self) -> Result<(), ProtocolError> {
        if matches!(self, Self::InputBatch { frames } if frames.len() > crate::MAX_INPUT_BATCH_FRAMES)
        {
            return Err(ProtocolError::InputBatchTooLarge);
        }
        Ok(())
    }
    const MAX_FRAME_BYTES: usize = MAX_DATAGRAM_BYTES;
}
impl WireMessage for DatagramS2C {
    const MAX_FRAME_BYTES: usize = MAX_DATAGRAM_BYTES;

    /// A datagram may contain one sample per visible ID and no unbounded entity list.
    fn validate(&self) -> Result<(), ProtocolError> {
        if let Self::AnimalsSnapshot {
            server_tick,
            animals,
        } = self
        {
            if !(1..=crate::AnimalPose::MAX_VISIBLE).contains(&animals.len()) {
                return Err(ProtocolError::InvalidAnimal);
            }
            for (i, pose) in animals.iter().enumerate() {
                pose.validate(*server_tick)?;
                if animals
                    .iter()
                    .take(i)
                    .any(|previous| previous.id == pose.id)
                {
                    return Err(ProtocolError::InvalidAnimal);
                }
            }
        }
        Ok(())
    }
}

impl crate::AnimalPose {
    pub const MAX_VISIBLE: usize = 24;

    /// Reject invalid coordinates before saturated casts, interpolation or selection.
    fn validate(&self, tick: crate::Tick) -> Result<(), ProtocolError> {
        use voxel_chunk::{Chunk, ChunkPos};
        let [x, y, z] = self.position;
        let [dx, dy, dz] = self.velocity;
        let height = (ChunkPos::MIN_Y * Chunk::SIZE) as f32
            ..(ChunkPos::MAX_Y * Chunk::SIZE) as f32;
        if self.id.0 == 0 || self.started.0 > tick.0 || !self.position.into_iter().all(f32::is_finite)
            || x.abs() >= i32::MAX as f32 || z.abs() >= i32::MAX as f32 || !height.contains(&y)
            // Velocity is in 1/256 blocks per second, including terminal falling speed.
            || dx.unsigned_abs() > 5*256 || dz.unsigned_abs() > 5*256 || !(-60*256..=9*256).contains(&dy)
        {
            return Err(ProtocolError::InvalidAnimal);
        }
        Ok(())
    }
}

impl crate::PlayerSnapshot {
    /// Measures this roster entry, including variable-length identity and sequence fields.
    pub fn wire_size(&self) -> Result<usize, ProtocolError> {
        Ok(postcard::experimental::serialized_size(self)?)
    }
}

impl crate::DropPose {
    /// Measures a pose including its variable-width network identity.
    pub fn wire_size(&self) -> Result<usize, ProtocolError> {
        Ok(postcard::experimental::serialized_size(self)?)
    }
}

impl StreamS2C {
    /// Measure the full length-prefixed envelope for worker diagnostics without allocating it.
    pub fn frame_len(&self) -> Result<usize, ProtocolError> {
        let envelope = Envelope {
            protocol_version: PROTOCOL_VERSION,
            payload: self,
        };
        Ok(size_of::<u32>()
            + postcard::experimental::serialized_size(&envelope)?)
    }
}

impl DatagramS2C {
    /// Measures the fixed portion of a drop frame using the actual envelope schema.
    pub fn drops_header_size(
        tick: crate::Tick,
    ) -> Result<usize, ProtocolError> {
        Self::DropsSnapshot {
            server_tick: tick,
            drops: Vec::new(),
        }
        .header_size()
    }
    /// Measures the complete empty roster frame except its variable-length count field.
    pub fn roster_header_size(
        tick: crate::Tick,
    ) -> Result<usize, ProtocolError> {
        Self::WorldSnapshot {
            server_tick: tick,
            players: Vec::new(),
        }
        .header_size()
    }

    /// Excludes the empty sequence prefix so either snapshot can budget its actual count.
    fn header_size(&self) -> Result<usize, ProtocolError> {
        use postcard::experimental::serialized_size;
        let envelope = Envelope {
            protocol_version: PROTOCOL_VERSION,
            payload: self,
        };
        Ok(size_of::<u32>() + serialized_size(&envelope)?
            - serialized_size(&0usize)?)
    }

    /// Includes the actual postcard sequence-length prefix in a candidate roster budget.
    pub fn roster_frame_size(
        header: usize,
        count: usize,
        entries: usize,
    ) -> Result<usize, ProtocolError> {
        Self::snapshot_frame_size(header, count, entries)
    }

    /// Adds the sequence prefix shared by both snapshot schemas to the exact entry sizes.
    pub fn snapshot_frame_size(
        header: usize,
        count: usize,
        entries: usize,
    ) -> Result<usize, ProtocolError> {
        Ok(header + postcard::experimental::serialized_size(&count)? + entries)
    }
}

/// Wire validation or compression failure.
#[derive(Debug, thiserror::Error)]
pub enum ProtocolError {
    #[error("frame exceeds channel size limit")]
    FrameTooLarge,
    #[error("too many input frames")]
    InputBatchTooLarge,
    #[error("invalid animal identity, command or pose")]
    InvalidAnimal,
    #[error("invalid pickup receipt")]
    InvalidPickup,
    #[error("frame length does not match its contents")]
    InvalidFrameLength,
    #[error("unsupported protocol version {0}")]
    VersionMismatch(u32),
    #[error("invalid postcard payload: {0}")]
    Postcard(#[from] postcard::Error),
    #[error("invalid chunk: {0}")]
    InvalidChunk(&'static str),
    #[error("chunk compression error: {0}")]
    Compression(#[from] std::io::Error),
}

/// Encodes a current-version envelope, budgeting the prefix before allocation.
pub fn encode_frame<T: WireMessage>(
    message: &T,
) -> Result<Vec<u8>, ProtocolError> {
    message.validate()?;
    let envelope = Envelope {
        protocol_version: PROTOCOL_VERSION,
        payload: message,
    };
    let size = postcard::experimental::serialized_size(&envelope)?;
    if size > T::MAX_FRAME_BYTES.saturating_sub(4) {
        return Err(ProtocolError::FrameTooLarge);
    }
    let len = u32::try_from(size).or(Err(ProtocolError::FrameTooLarge))?;
    let mut frame = vec![0; size + 4];
    let (header, body) = frame.split_at_mut(4);
    header.copy_from_slice(&len.to_le_bytes());
    if postcard::to_slice(&envelope, body)?.len() != size {
        return Err(ProtocolError::InvalidFrameLength);
    }
    Ok(frame)
}

/// Decodes exactly one complete frame, checking its version before reading the payload.
pub fn decode_frame<T: WireMessage>(frame: &[u8]) -> Result<T, ProtocolError> {
    let (header, body) = frame
        .split_first_chunk::<4>()
        .ok_or(ProtocolError::InvalidFrameLength)?;
    let size = u32::from_le_bytes(*header) as usize;
    if size > T::MAX_FRAME_BYTES.saturating_sub(4)
        || frame.len() > T::MAX_FRAME_BYTES
    {
        return Err(ProtocolError::FrameTooLarge);
    }
    if size != body.len() {
        return Err(ProtocolError::InvalidFrameLength);
    }
    let (version, payload) = postcard::take_from_bytes::<u32>(body)?;
    if version != PROTOCOL_VERSION {
        return Err(ProtocolError::VersionMismatch(version));
    }
    let (message, rest) = postcard::take_from_bytes(payload)?;
    if !rest.is_empty() {
        return Err(ProtocolError::InvalidFrameLength);
    }
    T::validate(&message)?;
    Ok(message)
}
