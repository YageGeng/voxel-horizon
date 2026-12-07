//! Fixed-step player movement and collision.

use bevy::ecs::query::QueryData;
use bevy::prelude::*;
use voxel_block::Aabb;
use voxel_physics::VoxelCollider;
use voxel_world::{ReadVoxels, VoxelReader, WorldView};

use crate::{
    InWater, Look, MoveIntent, OnGround, PhysicsPos, Player, Velocity,
};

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
    in_water: &'static mut InWater,
    pos: &'static mut PhysicsPos,
    intent: &'static MoveIntent,
    look: &'static Look,
}

impl PlayerBodyItem<'_, '_> {
    /// Advances the body by `dt`: accelerates towards the wished velocity,
    /// applies gravity and jumping or swims, then sweeps through the world,
    /// zeroing velocity on blocked axes.
    fn step(
        &mut self,
        view: &WorldView<'_, '_>,
        collider: &VoxelCollider<'_, WorldView<'_, '_>>,
        dt: f32,
    ) {
        let body = self.pos.body();
        let water = view.fluid_contact(body);
        self.in_water.set_if_neq(InWater(water.wet));
        let v = &mut self.velocity.0;
        let yaw = Quat::from_rotation_y(self.look.yaw);
        let wish = (yaw
            * Vec3::new(self.intent.wish.x, 0.0, -self.intent.wish.y))
        .normalize_or_zero();
        // Vanilla jumps from the ground in water up to 0.4 deep, and swims up anywhere deeper.
        let wading = self.on_ground.0 && water.depth <= Player::WADE_DEPTH;
        if water.wet {
            // Vanilla travel in water: a 0.8 drag per tick pulls the velocity toward a slow
            // stroke, a gentle sink or a rise while jumping, plus the current.
            let rise = if self.intent.jump && !wading {
                Player::SWIM_UP_SPEED
            } else {
                -Player::SINK_SPEED
            };
            let target = wish * Player::SWIM_SPEED
                + Vec3::Y * rise
                + water.flow * Player::CURRENT_SPEED;
            *v += (target - *v) * (1.0 - (-Player::WATER_DRAG * dt).exp());
            if self.intent.jump && wading {
                v.y = Player::JUMP_SPEED;
            }
        } else {
            // Horizontal: approach the wished velocity in yaw space.
            let speed = if self.intent.sprint {
                Player::SPRINT_SPEED
            } else {
                Player::WALK_SPEED
            };
            let target = wish * speed;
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
        }
        let falling = v.y <= 0.0;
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
        // Vanilla hops a swimmer pressing into a wall when the space a step higher is clear
        // of blocks and water, which lifts it onto a one-block shore.
        if water.wet && (sweep.blocked.x || sweep.blocked.z) {
            let raised = body.translated(Vec3::new(
                v.x * dt,
                Player::SHORE_HOP_HEIGHT + v.y * dt,
                v.z * dt,
            ));
            if collider.separation(raised) == Some(Vec3::ZERO)
                && !view.fluid_contact(raised).wet
            {
                tracing::debug!(
                    "player hops out of water at {}",
                    self.pos.curr
                );
                v.y = Player::SHORE_HOP_SPEED;
            }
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
                body.step(&view, &collider, dt);
            }
        }
    }
}
