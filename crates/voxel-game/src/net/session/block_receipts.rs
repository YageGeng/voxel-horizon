//! Pair the server's untyped block acknowledgements with this connection's reliable sends.

use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

use bevy::prelude::IVec3;
use voxel_block::{BlockId, Face};
use voxel_player::BlockCommitted;
use voxel_protocol::ControlC2S;

/// Starts reserve a position but never report an edit. Placements may replace the target.
enum Action {
    Start,
    Finish(BlockId),
    Place(BlockId, u8),
}

struct SentBlock {
    target: IVec3,
    action: Action,
    sent: Instant,
}

/// A broken correspondence silences feedback only, until this session is dropped.
#[derive(Default)]
pub(super) struct BlockReceipts {
    pending: VecDeque<SentBlock>,
    disabled: bool,
}

impl BlockReceipts {
    const LIMIT: usize = 512;
    const MAX_AGE: Duration = Duration::from_secs(2);

    /// Remember only requests that elicit a block ACK, after transport acceptance.
    pub(super) fn sent(&mut self, message: &ControlC2S) {
        if self.disabled {
            return;
        }
        let (target, action) = match *message {
            ControlC2S::StartMining { cell, .. } => (cell, Action::Start),
            ControlC2S::FinishMining {
                cell,
                expected_state,
            } => (cell, Action::Finish(BlockId(expected_state))),
            ControlC2S::PlaceBlock {
                target_cell,
                block_state,
                face,
                ..
            } => (target_cell, Action::Place(BlockId(block_state), face)),
            _ => return,
        };
        if self.pending.len() >= Self::LIMIT {
            self.disable("too many outstanding block requests");
            return;
        }
        self.pending.push_back(SentBlock {
            target: target.into(),
            action,
            sent: Instant::now(),
        });
    }

    /// Consume the exact head even on timeout or rejection. Searching by cell could
    /// mistake the next successful start for an earlier finish at the same coordinates.
    pub(super) fn receive(
        &mut self,
        cell: IVec3,
        accepted: bool,
        now: Instant,
    ) -> Option<BlockCommitted> {
        if self.disabled {
            return None;
        }
        let Some(request) = self.pending.pop_front() else {
            self.disable("unexpected block acknowledgement");
            return None;
        };
        // The authority returns the clicked cell on rejection, and either that
        // cell or the clicked face's neighbor for a successful placement.
        if request.target != cell
            && !matches!(request.action, Action::Place(_, face)
            if accepted && Face::ALL.get(usize::from(face))
                .and_then(|side| request.target.checked_add(side.normal())) == Some(cell))
        {
            self.disable("out-of-order block acknowledgement");
            return None;
        }
        if !accepted
            || now.saturating_duration_since(request.sent) > Self::MAX_AGE
        {
            return None;
        }
        match request.action {
            Action::Start => None,
            Action::Finish(state) => {
                Some(BlockCommitted::Break { cell, state })
            },
            Action::Place(state, _) => {
                Some(BlockCommitted::Place { cell, state })
            },
        }
    }

    /// Stop attempting to resynchronize until reconnect, without disrupting gameplay.
    fn disable(&mut self, reason: &str) {
        self.disabled = true;
        self.pending.clear();
        tracing::warn!(
            "disabled block confirmation sounds for this session: {reason}"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FINISH: ControlC2S = ControlC2S::FinishMining {
        cell: [0; 3],
        expected_state: 43,
    };
    const PLACE: ControlC2S = ControlC2S::PlaceBlock {
        target_cell: [0; 3],
        face: 0,
        block_state: 74,
        hit_point: [0.; 3],
        look_dir: [0., -1., 0.],
        sneaking: false,
    };

    /// Same-cell starts, failures and stale completions cannot steal the next accepted ACK.
    #[test]
    fn only_fresh_confirmations_emit_the_submitted_layer() {
        let mut receipts = BlockReceipts::default();
        for action in [
            ControlC2S::StartMining {
                cell: [0; 3],
                expected_state: 43,
                tool_slot: 0,
            },
            ControlC2S::CancelMining,
            ControlC2S::SelectHotbar { slot: 0 },
            ControlC2S::DropHeld { all: false },
            FINISH,
            PLACE,
            FINISH,
            PLACE,
        ] {
            receipts.sent(&action);
        }
        assert_eq!(receipts.pending.len(), 5);
        let now = Instant::now();
        assert_eq!(receipts.receive(IVec3::ZERO, true, now), None);
        assert_eq!(receipts.receive(IVec3::ZERO, false, now), None);
        assert_eq!(
            receipts.receive(IVec3::Y, true, now),
            Some(BlockCommitted::Place {
                cell: IVec3::Y,
                state: BlockId(74),
            })
        );
        assert_eq!(
            receipts.receive(IVec3::ZERO, true, now),
            Some(BlockCommitted::Break {
                cell: IVec3::ZERO,
                state: BlockId(43),
            })
        );
        assert_eq!(
            receipts.receive(IVec3::ZERO, true, now),
            Some(BlockCommitted::Place {
                cell: IVec3::ZERO,
                state: BlockId(74),
            })
        );
        receipts.sent(&FINISH);
        let late = now + Duration::from_secs(3);
        // A newer request may already be in flight. Its ACK must not be shifted
        // into the stale finish's position even at exactly the same cell.
        receipts.sent(&PLACE);
        receipts.pending.back_mut().unwrap().sent = late;
        assert_eq!(receipts.receive(IVec3::ZERO, true, late), None);
        assert_eq!(
            receipts.receive(IVec3::ZERO, true, late),
            Some(BlockCommitted::Place {
                cell: IVec3::ZERO,
                state: BlockId(74),
            })
        );
        assert!(receipts.pending.is_empty() && !receipts.disabled);
    }

    /// A missing, incompatible, duplicate or overflowed receipt fails closed for this session.
    #[test]
    fn invalid_sequences_silence_only_the_current_connection() {
        for (count, cell) in
            [(0, IVec3::ZERO), (1, IVec3::X), (513, IVec3::ZERO)]
        {
            let mut receipts = BlockReceipts::default();
            for _ in 0..count {
                receipts.sent(&PLACE);
            }
            assert_eq!(receipts.receive(cell, true, Instant::now()), None);
            assert!(receipts.disabled && receipts.pending.is_empty());
            receipts.sent(&FINISH);
            assert_eq!(
                receipts.receive(IVec3::ZERO, true, Instant::now()),
                None
            );
        }
        let mut fresh = BlockReceipts::default();
        fresh.sent(&FINISH);
        assert!(fresh.receive(IVec3::ZERO, true, Instant::now()).is_some());
        assert!(fresh.receive(IVec3::ZERO, true, Instant::now()).is_none());
        assert!(fresh.disabled);
    }
}
