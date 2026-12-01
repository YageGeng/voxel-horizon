//! Fixed-step swept collision and interpolation of a small spinning block.
use bevy::prelude::*;
use voxel_block::Aabb;
use voxel_chunk::{Chunk, ChunkPos};
use voxel_physics::{SolidQuery, Sweep, VoxelCollider};

use super::{DroppedItem, MergeSlot, merge::PendingMerge};
use crate::{ReadVoxels, VoxelReader};

#[derive(Clone, Copy, Debug)]
pub(super) struct DropMotion {
    previous: Vec3,
    pub(super) position: Vec3,
    velocity: Option<Vec3>,
}

impl DropMotion {
    const SIZE: f32 = 0.30;

    /// Starts interpolation at the launch position.
    pub(super) fn new(position: Vec3, velocity: Vec3) -> Self {
        Self {
            previous: position,
            position,
            velocity: Some(velocity),
        }
    }

    /// Resting drops can merge without interrupting a visible flight.
    pub(super) fn at_rest(&self) -> bool {
        self.velocity.is_none()
    }

    /// Returns the volume occupied by the physical item.
    fn bounds(&self) -> Aabb {
        let half = Vec3::splat(Self::SIZE * 0.5);
        Aabb {
            min: self.position - half,
            max: self.position + half,
        }
    }

    /// Sweeps against the same block shapes as the player, including slabs and fences.
    fn advance(
        &mut self,
        collider: &VoxelCollider<'_, impl SolidQuery>,
        dt: f32,
    ) {
        let Some(mut velocity) = self.velocity else {
            return;
        };
        self.previous = self.position;
        velocity.y = (velocity.y - 16. * dt).max(-32.);
        let half = Vec3::splat(Self::SIZE * 0.5);
        let hit = collider.sweep(self.bounds(), velocity * dt);
        self.position += hit.delta;
        // Keep ground stacks within the streamable world even when the bottom cell is mined.
        let low = (ChunkPos::MIN_Y * Chunk::SIZE) as f32 + half.y;
        let high = (ChunkPos::MAX_Y * Chunk::SIZE) as f32 - half.y;
        let at_floor = self.position.y <= low;
        let at_ceiling = self.position.y >= high;
        self.position.y = self.position.y.clamp(low, high);
        if velocity.y < 0. && (hit.blocked.y || at_floor) {
            self.velocity = None;
            self.previous = self.position;
        } else {
            velocity = Vec3::select(hit.blocked, Vec3::ZERO, velocity);
            if at_ceiling {
                velocity.y = velocity.y.min(0.);
            }
            self.velocity = Some(velocity);
        }
    }

    /// Keeps the physics center stable while the rendered block spins and bobs above the ground.
    pub(super) fn transform(&self, fraction: f32, time: f32) -> Transform {
        let mut center = self.previous.lerp(self.position, fraction);
        let phase = time * 2.4;
        if self.at_rest() {
            center.y += 0.025 * (1. + phase.sin());
        }
        Transform::from_translation(center)
            .with_rotation(Quat::from_rotation_y(time * 1.8))
            .with_scale(Vec3::splat(Self::SIZE))
    }
}

impl DroppedItem {
    /// Physical bounds used when validating a prospective terrain edit.
    pub(crate) fn bounds(&self) -> Aabb {
        self.motion.bounds()
    }

    /// Includes the contact skin so removing a supporting face wakes a sleeping body.
    pub(crate) fn contact_bounds(&self) -> Aabb {
        let body = self.bounds();
        let margin = Vec3::splat(2. * Sweep::SKIN);
        Aabb {
            min: body.min - margin,
            max: body.max + margin,
        }
    }

    /// Resumes physics against the edited terrain without interpolating through a new obstacle.
    pub(crate) fn wake(&mut self, offset: Vec3) {
        self.motion.position += offset;
        self.motion.previous = self.motion.position;
        self.motion.velocity.get_or_insert(Vec3::ZERO);
    }

    /// Advances active stacks and their pickup grace period in fixed game time.
    pub(super) fn step(
        time: Res<'_, Time<Fixed>>,
        world: VoxelReader<'_, '_>,
        mut commands: Commands<'_, '_>,
        mut drops: Query<'_, '_, (Entity, &mut Self, Option<&MergeSlot>)>,
    ) {
        let view = world.view();
        let collider = VoxelCollider::new(&view);
        let dt = time.delta_secs();
        for (id, mut item, indexed) in &mut drops {
            if item.motion.at_rest() && item.pickup_delay <= 0. {
                continue;
            }
            if !item.motion.at_rest() {
                item.motion.advance(&collider, dt);
            }
            if item.pickup_delay > 0. {
                item.pickup_delay = (item.pickup_delay - dt).max(0.);
            }
            let next = MergeSlot::for_item(&item);
            if next.as_ref() != indexed {
                match next {
                    Some(key) => {
                        commands.entity(id).insert((key, PendingMerge));
                    }
                    None => {
                        commands.entity(id).remove::<MergeSlot>();
                    }
                }
            }
        }
    }

    /// Interpolates airborne movement between fixed steps, even on high-refresh displays.
    pub(super) fn animate(
        time: Res<'_, Time>,
        fixed: Res<'_, Time<Fixed>>,
        mut drops: Query<'_, '_, (&Self, &mut Transform)>,
    ) {
        for (item, mut transform) in &mut drops {
            *transform = item
                .motion
                .transform(fixed.overstep_fraction(), time.elapsed_secs());
        }
    }
}
