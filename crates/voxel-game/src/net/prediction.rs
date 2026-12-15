//! Local simulation and replay at the same fixed boundaries as the server.

use std::collections::VecDeque;

use bevy::{ecs::query::QueryData, prelude::*};
use typed_builder::TypedBuilder;
use voxel_physics::{
    MovementInput, PLAYER_FIXED_DT, PlayerMotion, VoxelCollider,
};
use voxel_player::{
    InWater, LocalPlayer, Look, MoveIntent, OnGround, PhysicsPos, Velocity,
    VisualOffset,
};
use voxel_protocol::{
    InputSeq, MAX_INPUT_BATCH_FRAMES, PlayerInputFrame, PlayerSnapshot,
};
use voxel_world::{ReadVoxels, VoxelReader, WorldView};

use super::NetSession;

/// A local body's unacknowledged steps, ordered oldest first across sequence wrap.
#[derive(Component, Default)]
pub struct PredictionBuffer {
    sequence: u32,
    history: VecDeque<(PlayerInputFrame, PlayerMotion)>,
}

/// Components that move together when predicting or restoring a simulation boundary.
#[derive(QueryData, TypedBuilder)]
#[query_data(mutable)]
pub(super) struct PredictedBody {
    position: &'static mut PhysicsPos,
    velocity: &'static mut Velocity,
    ground: &'static mut OnGround,
    water: &'static mut InWater,
    offset: &'static mut VisualOffset,
    buffer: &'static mut PredictionBuffer,
}

impl PredictedBodyItem<'_, '_> {
    /// Maximum distance between states considered equivalent during reconciliation.
    const CORRECTION_TOLERANCE: f32 = 0.02;
    /// Larger positional corrections snap immediately instead of blending the camera.
    const SMOOTHING_DISTANCE: f32 = 4.0;

    /// Restores the complete collision state and interpolation endpoints together.
    fn apply(&mut self, previous: Vec3, motion: PlayerMotion) {
        self.position.prev = previous;
        self.position.curr = motion.position;
        self.velocity.0 = motion.velocity;
        self.ground.0 = motion.on_ground;
        self.water.set_if_neq(InWater(motion.in_water));
    }
}

impl PredictionBuffer {
    /// Maximum unacknowledged steps retained for replay.
    const HISTORY_LIMIT: usize = 128;

    /// Runs the wire input against the currently resident terrain, freezing at an unloaded boundary.
    fn step(
        frame: PlayerInputFrame,
        motion: &mut PlayerMotion,
        view: &WorldView<'_, '_>,
    ) {
        let feet = motion.position.floor().as_ivec3();
        if voxel_chunk::ChunkPos::from_world(feet).0.in_world()
            && view.block(feet).is_some()
        {
            let input = MovementInput::from_quantized(
                frame.wish,
                frame.flags,
                frame.yaw,
                frame.pitch,
            );
            motion.step(
                &VoxelCollider::new(view),
                |body| view.fluid_contact(body),
                input,
                PLAYER_FIXED_DT,
            );
        }
    }

    /// Records exactly one quantized input and resulting state per local simulation tick.
    pub(super) fn predict(
        reader: VoxelReader<'_, '_>,
        mut players: Query<
            '_,
            '_,
            (PredictedBody, &MoveIntent, &Look),
            With<LocalPlayer>,
        >,
    ) {
        let view = reader.view();
        for (mut body, intent, look) in &mut players {
            let (wish, flags, yaw, pitch) =
                intent.movement(look).to_quantized();
            // Zero is the server's initial acknowledgement, so start with one.
            body.buffer.sequence = body.buffer.sequence.wrapping_add(1);
            let frame = PlayerInputFrame::builder()
                .seq(InputSeq(body.buffer.sequence))
                .wish(wish)
                .flags(flags)
                .yaw(yaw)
                .pitch(pitch)
                .build();
            let previous = body.position.curr;
            let mut motion = PlayerMotion::builder()
                .position(previous)
                .velocity(body.velocity.0)
                .on_ground(body.ground.0)
                .in_water(body.water.0)
                .build();
            Self::step(frame, &mut motion, &view);
            body.apply(previous, motion);
            if body.buffer.history.len() == Self::HISTORY_LIMIT {
                body.buffer.history.pop_front();
            }
            body.buffer.history.push_back((frame, motion));
        }
    }

    /// Returns the newest unacknowledged suffix in simulation order for redundant delivery.
    pub(super) fn batch(&self) -> Vec<PlayerInputFrame> {
        self.history
            .iter()
            .skip(self.history.len().saturating_sub(MAX_INPUT_BATCH_FRAMES))
            .map(|(frame, _)| *frame)
            .collect()
    }

    /// Rewinds to the acknowledged boundary and replays outstanding inputs before camera presentation.
    pub(super) fn reconcile(
        mut session: ResMut<'_, NetSession>,
        reader: VoxelReader<'_, '_>,
        fixed: Res<'_, Time<Fixed>>,
        mut players: Query<'_, '_, PredictedBody, With<LocalPlayer>>,
    ) {
        let Ok(mut body) = players.single_mut() else {
            return;
        };
        let Some(snapshot) = session.authority.take() else {
            return;
        };
        body.reconcile(&snapshot, &reader.view(), fixed.overstep_fraction());
    }
}

impl PredictedBodyItem<'_, '_> {
    /// Prunes confirmed history and preserves visual continuity for corrections within four blocks.
    fn reconcile(
        &mut self,
        snapshot: &PlayerSnapshot,
        view: &WorldView<'_, '_>,
        fraction: f32,
    ) {
        let ack = snapshot.last_acked_seq;
        let mut confirmed = None;
        while self
            .buffer
            .history
            .front()
            .is_some_and(|(f, _)| ack.0.wrapping_sub(f.seq.0) < (1 << 31))
        {
            if let Some((frame, predicted)) = self.buffer.history.pop_front()
                && frame.seq == ack
            {
                confirmed = Some(predicted);
            }
        }
        let mut motion = PlayerMotion::builder()
            .position(snapshot.position.into())
            .velocity(snapshot.velocity.into())
            .on_ground(snapshot.on_ground)
            .in_water(snapshot.in_water)
            .build();
        if confirmed.is_some_and(|p| {
            p.position.distance(motion.position) <= Self::CORRECTION_TOLERANCE
                && p.velocity.distance(motion.velocity)
                    <= Self::CORRECTION_TOLERANCE
                && p.on_ground == motion.on_ground
                && p.in_water == motion.in_water
        }) {
            return;
        }
        // Both sides of the visual correction must use the same monotonic
        // interpolation as the player transform to avoid a one-cell sampling error.
        let displayed = self
            .position
            .prev
            .lerp_monotonic(self.position.curr, fraction)
            + self.offset.0;
        let mut previous = motion.position;
        for (frame, predicted) in &mut self.buffer.history {
            previous = motion.position;
            PredictionBuffer::step(*frame, &mut motion, view);
            *predicted = motion;
        }
        let correction =
            displayed - previous.lerp_monotonic(motion.position, fraction);
        self.offset.0 = if self.position.curr.distance(motion.position)
            <= Self::SMOOTHING_DISTANCE
        {
            correction
        } else {
            Vec3::ZERO
        };
        self.apply(previous, motion);
    }
}
