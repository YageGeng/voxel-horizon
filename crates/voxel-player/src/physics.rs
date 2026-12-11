//! Fixed-step player movement and collision.

use bevy::ecs::query::QueryData;
use bevy::prelude::*;
use voxel_block::Aabb;
use voxel_physics::{MovementInput, PlayerMotion, VoxelCollider};
use voxel_world::{ReadVoxels, VoxelReader, WorldView};

use crate::{
    InWater, Look, MoveIntent, OnGround, PhysicsPos, Player, Velocity,
};

impl MoveIntent {
    /// Captures the held movement controls and facing at a simulation boundary.
    pub fn movement(&self, look: &Look) -> MovementInput {
        MovementInput::builder()
            .wish(self.wish)
            .jump(self.jump)
            .sprint(self.sprint)
            .yaw(look.yaw)
            .pitch(look.pitch)
            .build()
    }
}

impl PhysicsPos {
    /// The player's collision box at the latest step.
    #[must_use]
    pub fn body(&self) -> Aabb {
        PlayerMotion::body_at(self.curr)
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
        // Both ECS simulation and network replay use the same movement state transition.
        let mut motion = PlayerMotion::builder()
            .position(self.pos.curr)
            .velocity(self.velocity.0)
            .on_ground(self.on_ground.0)
            .in_water(self.in_water.0)
            .build();
        let input = self.intent.movement(self.look);
        motion.step(collider, |body| view.fluid_contact(body), input, dt);
        self.pos.curr = motion.position;
        self.velocity.0 = motion.velocity;
        self.on_ground.0 = motion.on_ground;
        self.in_water.set_if_neq(InWater(motion.in_water));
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
