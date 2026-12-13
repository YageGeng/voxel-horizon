//! A connection-wide increasing sequence bounds stale history to live subscriptions.
use super::*;

/// Only active keys and packets ahead of their ordered announcement consume memory.
#[derive(Default)]
pub(super) struct Subscriptions {
    next: u64,
    active: HashMap<IVec2, u64>,
    early: Vec<StreamS2C>,
}

impl Subscriptions {
    /// Read the lifetime on every independent wire path, including split baselines.
    fn identity(stream: &StreamS2C) -> Option<(ChunkEpoch, IVec2, u64)> {
        match stream {
            StreamS2C::Column(p) => {
                Some((p.epoch, IVec2::from_array(p.key), p.subscription))
            },
            StreamS2C::ChunkSnapshot(p) => {
                Some((p.epoch, IVec2::new(p.pos[0], p.pos[2]), p.subscription))
            },
            StreamS2C::ChunkDelta(p) => {
                Some((p.epoch, IVec2::new(p.pos[0], p.pos[2]), p.subscription))
            },
            StreamS2C::YsmPackChunk { .. } => None,
        }
    }

    /// Retain early frames only until the reliable stream catches up. Old IDs never reopen.
    pub(super) fn admit(
        &mut self,
        stream: StreamS2C,
        epoch: Option<ChunkEpoch>,
    ) -> Result<Option<StreamS2C>, String> {
        let Some((incoming, key, id)) = Self::identity(&stream) else {
            return Ok(None);
        };
        if Some(incoming) != epoch {
            return Ok(None);
        }
        if id >= self.next {
            if self.early.len() >= 64 {
                return Err("too many unannounced terrain frames".into());
            }
            self.early.push(stream);
            return Ok(None);
        }
        Ok((self.active.get(&key) == Some(&id)).then_some(stream))
    }

    /// Ordered controls form a watermark, avoiding a tombstone for every place ever visited.
    pub(super) fn open(
        &mut self,
        key: IVec2,
        id: u64,
    ) -> Result<Vec<StreamS2C>, String> {
        if id != self.next || self.active.contains_key(&key) {
            return Err("unexpected column subscription".into());
        }
        self.next += 1;
        self.active.insert(key, id);
        Ok(self
            .early
            .extract_if(.., |p| {
                Self::identity(p).is_some_and(|(_, _, seq)| seq == id)
            })
            .collect())
    }

    /// Controls arrive in order, so no old retirement can overtake a new announcement.
    pub(super) fn close(&mut self, key: IVec2) {
        self.active.remove(&key);
    }
}
