//! Fixed-step state of an authenticated player's streaming anchor.

use std::collections::VecDeque;

use bevy::prelude::*;
use typed_builder::TypedBuilder;
use voxel_chunk::ChunkPos;
use voxel_physics::{
    MovementInput, PLAYER_FIXED_DT, PlayerMotion, VoxelCollider,
};
use voxel_protocol::{InputSeq, PlayerId, PlayerInputFrame, PlayerSnapshot};
use voxel_world::{ReadVoxels, VoxelReader};

use crate::{
    actions::MiningSession,
    metrics::{Phase, ServerTickMetrics},
    sessions::ServerSessions,
};

/// Authoritative movement and block interaction state attached to the streaming anchor.
#[derive(Component, TypedBuilder)]
#[builder(builder_method(vis = "pub(crate)"), builder_type(vis = "pub(crate)"))]
pub struct ServerPlayer {
    pub id: PlayerId,
    /// Catalog-validated selection retained across connections.
    #[builder(default)]
    pub appearance: voxel_protocol::PlayerAppearanceWire,
    #[builder(default)]
    pub inventory:
        voxel_inventory::Container<{ voxel_inventory::PLAYER_INVENTORY_SLOTS }>,
    #[builder(default)]
    pub hotbar: u8,
    #[builder(default)]
    pub carried: Option<voxel_inventory::ItemStack>,
    #[builder(default)]
    pub(crate) menu: Option<crate::containers::OpenMenu>,
    #[builder(default)]
    pub(crate) grid: voxel_inventory::Container<9>,
    #[builder(default)]
    pub(crate) swing_tick: Option<voxel_protocol::Tick>,
    #[builder(default)]
    pub(crate) extra_anim: Option<(String, voxel_protocol::Tick, bool)>,
    pub motion: PlayerMotion,
    #[builder(default = InputSeq(0))]
    pub last_acked_seq: InputSeq,
    #[builder(default)]
    inputs: VecDeque<PlayerInputFrame>,
    #[builder(default)]
    pub(crate) mining: Option<MiningSession>,
    #[builder(default)]
    pub(crate) yaw: f32,
    #[builder(default)]
    pub(crate) pitch: f32,
}

impl ServerPlayer {
    pub(crate) const REACH: f32 = 5.5;

    /// Projects private inventory and simulation state into a public presentation frame.
    pub(crate) fn action(&self) -> voxel_protocol::RemoteActionState {
        voxel_protocol::RemoteActionState::builder()
            .main_hand(self.inventory.stack(self.hotbar.into()).map(Into::into))
            .off_hand(
                self.inventory
                    .stack(voxel_inventory::OFFHAND)
                    .map(Into::into),
            )
            .swing_tick(self.swing_tick)
            .extra_anim(self.extra_anim.clone())
            .build()
    }

    /// Serializes occupied slots with their original indices, including the offhand.
    pub(crate) fn inventory_sync(&self) -> voxel_protocol::ControlS2C {
        voxel_protocol::ControlS2C::InventorySync {
            hotbar: self.hotbar,
            slots: self
                .inventory
                .as_ref()
                .iter()
                .enumerate()
                .filter_map(|(i, stack)| stack.map(|s| (i as u8, s.into())))
                .collect(),
            carried: self.carried.map(Into::into),
        }
    }

    /// Uses the server's latest accepted orientation for a throw.
    pub(crate) fn facing(&self) -> Dir3 {
        (Quat::from_rotation_y(self.yaw) * Quat::from_rotation_x(self.pitch))
            * Dir3::NEG_Z
    }

    /// Returns the eye position used for both reach checks and selection rays.
    pub(crate) fn eye(&self) -> Vec3 {
        self.motion.position + Vec3::Y * 1.62
    }

    /// Creates an idle body at the authoritative spawn point.
    pub(crate) fn new(id: PlayerId, position: Vec3) -> Self {
        Self::builder()
            .id(id)
            .motion(
                PlayerMotion::builder()
                    .position(position)
                    .velocity(Vec3::ZERO)
                    .on_ground(false)
                    .in_water(false)
                    .build(),
            )
            .build()
    }

    /// Retains the newest unique suffix, comparing wrapping sequence numbers within half a cycle.
    pub(crate) fn enqueue(&mut self, frames: Vec<PlayerInputFrame>) {
        for frame in frames {
            let tail =
                self.inputs.back().map_or(self.last_acked_seq, |f| f.seq);
            if frame.yaw.is_finite()
                && frame.pitch.is_finite()
                && (1..(1 << 31)).contains(&frame.seq.0.wrapping_sub(tail.0))
            {
                if self.inputs.len() == 32 {
                    self.inputs.pop_front();
                }
                self.inputs.push_back(frame);
            }
        }
    }

    /// Consumes at most one input per loaded player and advances the authoritative tick counter.
    pub(crate) fn simulate(
        reader: VoxelReader<'_, '_>,
        mut players: Query<'_, '_, (&mut Self, &mut Transform)>,
        mut sessions: ResMut<'_, ServerSessions>,
        mut metrics: ResMut<'_, ServerTickMetrics>,
    ) {
        // Time just movement inside the concurrent terrain/drop simulation interval.
        let started = std::time::Instant::now();
        sessions.tick = sessions.tick.wrapping_add(1);
        let view = reader.view();
        let collider = VoxelCollider::new(&view);
        for (mut player, mut anchor) in &mut players {
            let feet = player.motion.position.floor().as_ivec3();
            // Freeze simulation until the authoritative terrain is available.
            if !ChunkPos::from_world(feet).0.in_world()
                || view.block(feet).is_none()
            {
                continue;
            }
            let (wish, flags) = if let Some(frame) = player.inputs.pop_front() {
                player.last_acked_seq = frame.seq;
                player.yaw = frame.yaw;
                player.pitch = frame.pitch;
                (frame.wish, frame.flags)
            } else {
                ([0, 0], 0)
            };
            let input = MovementInput::from_quantized(
                wish,
                flags,
                player.yaw,
                player.pitch,
            );
            player.motion.step(
                &collider,
                |body| view.fluid_contact(body),
                input,
                PLAYER_FIXED_DT,
            );
            anchor.translation = player.motion.position;
        }
        metrics.record(Phase::Players, started.elapsed());
    }

    /// Captures movement and its input acknowledgement at the same simulation boundary.
    pub(crate) fn snapshot(&self) -> PlayerSnapshot {
        PlayerSnapshot::builder()
            .player_id(self.id.clone())
            .position(self.motion.position.to_array())
            .velocity(self.motion.velocity.to_array())
            .yaw(self.yaw)
            .pitch(self.pitch)
            .on_ground(self.motion.on_ground)
            .in_water(self.motion.in_water)
            .last_acked_seq(self.last_acked_seq)
            .build()
    }

    /// Measures interaction reach from the player's eye to the center of a voxel.
    pub(crate) fn reaches(&self, cell: IVec3) -> bool {
        self.eye()
            .distance_squared(cell.as_vec3() + Vec3::splat(0.5))
            <= Self::REACH * Self::REACH
    }
}
