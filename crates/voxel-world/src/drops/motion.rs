//! Fixed-step swept collision and interpolation of a small spinning block.
use bevy::ecs::query::QueryData;
use bevy::prelude::*;
use voxel_block::Aabb;
use voxel_chunk::{Chunk, ChunkPos};
use voxel_physics::{SolidQuery, Sweep, VoxelCollider};

use super::{DropIndex, DroppedItem, MergeSlot, merge::PendingMerge};
use crate::{FluidContact, ReadVoxels, VoxelReader};

#[derive(Clone, Copy, Debug)]
pub(super) struct DropMotion {
    previous: Vec3,
    pub(super) position: Vec3,
    velocity: Option<Vec3>,
    /// Whether the last step floated in water, where a stack bobs without ever resting.
    pub(super) floating: bool,
}

impl DropMotion {
    const SIZE: f32 = 0.30;
    /// Vanilla `ItemEntity` floats once water reaches this far above its bottom.
    const FLOAT_DEPTH: f32 = 0.1;
    /// Steady rise of the vanilla 0.0005-per-tick lift against its 0.98 drag, per second.
    const RISE_SPEED: f32 = 0.49;
    /// Steady speeds the vanilla 0.014-per-tick current reaches against the horizontal
    /// (0.99 × 0.98) and vertical (0.98) per-tick drags, per second.
    const CURRENT_SPEED: Vec3 = Vec3::new(9.12, 13.72, 9.12);
    /// Those per-tick drags as continuous decay rates: -ln(drag) × 20 ticks per second.
    const WATER_DRAG: Vec3 = Vec3::new(0.605, 0.404, 0.605);

    /// Starts interpolation at the launch position.
    pub(super) fn new(position: Vec3, velocity: Vec3) -> Self {
        Self {
            previous: position,
            position,
            velocity: Some(velocity),
            floating: false,
        }
    }

    /// Current velocity, zero at rest.
    pub(super) fn velocity(&self) -> Vec3 {
        self.velocity.unwrap_or(Vec3::ZERO)
    }

    /// Resting drops can merge without interrupting a visible flight.
    pub(super) fn at_rest(&self) -> bool {
        self.velocity.is_none()
    }

    /// Sweeps against the same block shapes as the player, including slabs and fences.
    /// In `water` deeper than the vanilla float depth the stack drifts up and downstream
    /// instead of falling.
    fn advance(
        &mut self,
        collider: &VoxelCollider<'_, impl SolidQuery>,
        water: FluidContact,
        dt: f32,
    ) {
        let Some(mut velocity) = self.velocity else {
            return;
        };
        self.previous = self.position;
        self.floating = water.depth > Self::FLOAT_DEPTH;
        if self.floating {
            // Items follow the normalized flow, unlike players, as in vanilla.
            let current = water.flow.normalize_or_zero() * Self::CURRENT_SPEED;
            let target = current + Vec3::Y * Self::RISE_SPEED;
            velocity += (target - velocity)
                * (Vec3::ONE - (-Self::WATER_DRAG * dt).exp());
        } else {
            velocity.y = (velocity.y - 16. * dt).max(-32.);
        }
        let half = Vec3::splat(Self::SIZE * 0.5);
        let hit = collider
            .sweep(DroppedItem::bounds_at(self.position), velocity * dt);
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

/// A drop whose render transform follows its interpolated physics state.
#[derive(QueryData)]
#[query_data(mutable)]
pub(super) struct AnimatedDrop {
    id: Entity,
    item: Ref<'static, DroppedItem>,
    transform: &'static mut Transform,
    /// Model offset inside the physical box, present once the model is attached.
    pose: Option<&'static super::render::GroundPose>,
}

impl DroppedItem {
    /// Maximum distance from the center used for broad-phase edit contacts.
    pub(crate) const CONTACT_RADIUS: f32 =
        DropMotion::SIZE * 0.5 + 2. * Sweep::SKIN;

    /// Calculates physical stack bounds without constructing an entity for a prospective spill.
    pub(crate) fn bounds_at(position: Vec3) -> Aabb {
        let half = Vec3::splat(DropMotion::SIZE * 0.5);
        Aabb {
            min: position - half,
            max: position + half,
        }
    }

    /// Physical bounds used when validating a prospective terrain edit.
    pub(crate) fn bounds(&self) -> Aabb {
        Self::bounds_at(self.motion.position)
    }

    /// Includes the contact skin so removing a supporting face wakes a sleeping body.
    pub(crate) fn contact_bounds(&self) -> Aabb {
        let center = self.position();
        let margin = Vec3::splat(Self::CONTACT_RADIUS);
        Aabb {
            min: center - margin,
            max: center + margin,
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
        mut index: ResMut<'_, DropIndex>,
        mut drops: Query<'_, '_, (Entity, &mut Self, Option<&MergeSlot>)>,
    ) {
        let view = world.view();
        let collider = VoxelCollider::new(&view);
        let registry = world.registry();
        let dt = time.delta_secs();
        for (id, mut item, indexed) in &mut drops {
            // A resting stack checks only its own cell, so dry stacks stay asleep cheaply.
            let in_fluid = view
                .block(item.position().floor().as_ivec3())
                .is_some_and(|cell| registry.state(cell).fluid.is_some());
            if item.motion.at_rest() && item.pickup_delay <= 0. && !in_fluid {
                continue;
            }
            let water = if in_fluid || !item.motion.at_rest() {
                view.fluid_contact(item.bounds())
            } else {
                FluidContact::default()
            };
            if water.depth > DropMotion::FLOAT_DEPTH {
                item.motion.velocity.get_or_insert(Vec3::ZERO);
            }
            if !item.motion.at_rest() {
                item.motion.advance(&collider, water, dt);
                index.track(id, item.position());
            }
            if item.pickup_delay > 0. {
                item.pickup_delay = (item.pickup_delay - dt).max(0.);
            }
            let next = MergeSlot::for_item(&item);
            if next.as_ref() != indexed {
                match next {
                    Some(key) => {
                        commands.entity(id).insert((key, PendingMerge));
                    },
                    None => {
                        commands.entity(id).remove::<MergeSlot>();
                    },
                }
            }
        }
    }

    /// Interpolates airborne movement between fixed steps, even on high-refresh displays.
    pub(super) fn animate(
        time: Res<'_, Time>,
        fixed: Res<'_, Time<Fixed>>,
        mut index: ResMut<'_, DropIndex>,
        mut drops: Query<'_, '_, AnimatedDrop>,
    ) {
        for mut drop in &mut drops {
            // Public ECS callers may replace a mutable stack without triggering an insert hook.
            if drop.item.is_changed() {
                index.track(drop.id, drop.item.position());
            }
            let body = drop
                .item
                .motion
                .transform(fixed.overstep_fraction(), time.elapsed_secs());
            // The model's ground pose is relative to the spinning, bobbing physical box.
            *drop.transform = drop.pose.map_or(body, |pose| body * pose.0);
        }
    }
}
