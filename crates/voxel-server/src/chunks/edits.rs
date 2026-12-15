//! Translate committed edits into incremental updates or complete repairs.
use super::*;

impl ChunkReplicator {
    /// Record changes even when a reliable control is blocked for this peer.
    pub(super) fn edited(&mut self, edit: &ChunkEdited) {
        let key = edit.pos.0.xz();
        // A running encoder owns an immutable baseline, including any already sent fragments.
        // Changes before capture are already in the future snapshot; later ones must follow it.
        let encoding = self.jobs.contains_key(&key);
        if !encoding
            && (!self.installed.contains_key(&key)
                || self.pending.contains(&key))
        {
            return;
        }
        if self.repairs.contains(&key) {
            return;
        }
        if self.deltas.len() >= MAX_PENDING_DELTAS {
            // Keep one repair per subscription, including the first in-flight delivery.
            self.repairs.insert(key);
            return;
        }
        let Some(&subscription) = self.subscriptions.get(&key) else {
            return;
        };
        self.deltas.push_back(
            ChunkDelta::builder()
                .epoch(self.epoch)
                .subscription(subscription)
                .pos(edit.pos.0.to_array())
                .base_rev(edit.rev.0.wrapping_sub(1))
                .new_rev(edit.rev.0)
                .edits(
                    edit.edits
                        .iter()
                        // Preserve the operation when translating the local coordinate.
                        .map(|&(pos, op)| (pos.index() as u16, op))
                        .collect(),
                )
                .build(),
        );
    }

    /// Prioritize small edits and repair missed revisions with an authoritative column.
    pub(super) fn send_edits(
        &mut self,
        ctx: &mut ChunkDelivery<'_, '_, '_>,
    ) -> Result<(), NetError> {
        // Skip blocked columns in place so unrelated edits can progress without reordering
        // the deferred suffix or giving each compression job its own unbounded queue.
        let mut index = 0;
        let mut sent = 0;
        while sent < 32
            && let Some(front) = self.deltas.get(index)
        {
            let pos = ChunkPos(front.pos.into());
            let key = pos.0.xz();
            if self.jobs.contains_key(&key) {
                index += 1;
                continue;
            }
            let Some(delta) = self.deltas.remove(index) else {
                break;
            };
            let Some(revisions) = self.installed.get_mut(&key) else {
                continue;
            };
            let Some(rev) =
                revisions.get_mut(pos.0.y.abs_diff(ChunkPos::MIN_Y) as usize)
            else {
                continue;
            };
            if *rev != delta.base_rev {
                if *rev < delta.new_rev {
                    self.request(self.epoch, pos);
                }
                continue;
            }
            let new_rev = delta.new_rev;
            let message = StreamS2C::ChunkDelta(delta);
            if let Err(err) = ctx.host.send_stream_ref(ctx.conn, &message) {
                if let StreamS2C::ChunkDelta(delta) = message {
                    self.deltas.push_front(delta);
                }
                return Err(err);
            }
            *rev = new_rev;
            sent += 1;
        }
        Ok(())
    }
}
