//! Fixed-step player movement and collision.

use bevy::ecs::query::QueryData;
use bevy::prelude::*;
use voxel_block::Aabb;
use voxel_physics::{SolidQuery, VoxelCollider};
use voxel_world::{ReadVoxels, VoxelReader};

use crate::{Look, MoveIntent, OnGround, PhysicsPos, Player, Velocity};

impl PhysicsPos {
    /// The player's collision box at the latest step.
    #[must_use]
    pub fn body(&self) -> Aabb {
        let center = self.curr + Vec3::Y * Player::HALF_EXTENTS.y;
        Aabb {
            min: center - Player::HALF_EXTENTS,
            max: center + Player::HALF_EXTENTS,
        }
    }
    /// Checks whether the proposed collision shapes would intersect this player's current body.
    pub(crate) fn overlaps_block(
        &self,
        cell: IVec3,
        state: &voxel_block::BlockState,
    ) -> bool {
        let body = self.body();
        state
            .collision
            .iter()
            .any(|shape| body.intersects(&shape.translated(cell.as_vec3())))
    }
}

/// The components one physics step reads and writes.
#[derive(QueryData)]
#[query_data(mutable)]
pub(crate) struct PlayerBody {
    velocity: &'static mut Velocity,
    on_ground: &'static mut OnGround,
    pos: &'static mut PhysicsPos,
    intent: &'static MoveIntent,
    look: &'static Look,
}

impl PlayerBodyItem<'_, '_> {
    /// Advances the body by `dt`: accelerates towards the wished
    /// velocity, applies gravity and jumping, then sweeps through the
    /// world, zeroing velocity on blocked axes.
    fn step<Q: SolidQuery>(
        &mut self,
        collider: &VoxelCollider<'_, Q>,
        dt: f32,
    ) {
        let v = &mut self.velocity.0;
        // Horizontal: approach the wished velocity in yaw space.
        let yaw = Quat::from_rotation_y(self.look.yaw);
        let wish =
            yaw * Vec3::new(self.intent.wish.x, 0.0, -self.intent.wish.y);
        let speed = if self.intent.sprint {
            Player::SPRINT_SPEED
        } else {
            Player::WALK_SPEED
        };
        let target = wish.normalize_or_zero() * speed;
        let accel = if self.on_ground.0 {
            Player::GROUND_ACCEL
        } else {
            Player::AIR_ACCEL
        };
        let horizontal = Vec2::new(v.x, v.z)
            .move_towards(Vec2::new(target.x, target.z), accel * dt);
        v.x = horizontal.x;
        v.z = horizontal.y;
        // Vertical: gravity and jumping.
        v.y = (v.y - Player::GRAVITY * dt).max(-Player::TERMINAL_SPEED);
        if self.on_ground.0 && self.intent.jump {
            v.y = Player::JUMP_SPEED;
        }
        let falling = v.y <= 0.0;
        let body = self.pos.body();
        let delta = *v * dt;
        let sweep = if self.on_ground.0 && falling {
            collider.sweep_with_step(body, delta, Player::STEP_HEIGHT)
        } else {
            collider.sweep(body, delta)
        };
        if falling && sweep.delta.y > 0.0 {
            tracing::debug!(
                "player stepped up {} blocks at {}",
                sweep.delta.y,
                self.pos.curr
            );
        }
        if sweep.blocked.x {
            v.x = 0.0;
        }
        if sweep.blocked.y {
            v.y = 0.0;
        }
        if sweep.blocked.z {
            v.z = 0.0;
        }
        self.on_ground.0 = sweep.blocked.y && falling;
        self.pos.curr += sweep.delta;
    }
}

impl Player {
    /// Steps every player. A player whose feet chunk is not loaded stays
    /// frozen, so nobody falls through terrain that has not arrived yet.
    pub(crate) fn step_physics(
        time: Res<'_, Time>,
        world: VoxelReader<'_, '_>,
        mut players: Query<'_, '_, PlayerBody, With<Player>>,
    ) {
        let dt = time.delta_secs();
        let view = world.view();
        let collider = VoxelCollider::new(&view);
        for mut body in &mut players {
            body.pos.prev = body.pos.curr;
            if world.block(body.pos.curr.floor().as_ivec3()).is_some() {
                body.step(&collider, dt);
            }
        }
    }
}
