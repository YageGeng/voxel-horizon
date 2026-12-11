//! Active ground stacks and their in-memory streaming lifecycle.
mod index;
mod merge;
mod motion;
mod streaming;

pub(crate) use index::{DropBin, DropIndex};
use merge::GroundStacks;
pub(crate) use merge::MergeSlot;

use bevy::prelude::*;
use voxel_block::Face;
use voxel_chunk::{Chunk, ChunkPos};
use voxel_inventory::{Container, Item, ItemStack};
use voxel_physics::SolidQuery;
use voxel_state::GameState;

use crate::{ChunkMap, StreamingSet};
use motion::DropMotion;
pub(crate) use streaming::DormantDrops;

/// One collectible stack. Its simulation position is independent of visual rotation and bobbing.
#[derive(Component, Clone, Copy, Debug, typed_builder::TypedBuilder)]
#[builder(builder_method(vis = ""), builder_type(vis = ""))]
#[require(Transform)]
#[component(on_insert = DropIndex::inserted, on_discard = DropIndex::discarded)]
pub struct DroppedItem {
    /// Session identity travels with dormant stacks when terrain unloads.
    #[builder(default)]
    pub replication_id: Option<u64>,
    stack: ItemStack,
    motion: DropMotion,
    pickup_delay: f32,
}

impl DroppedItem {
    /// Creates a physical stack with a short grace period so its launch is visible.
    pub fn new(
        stack: ItemStack,
        position: Vec3,
        velocity: Vec3,
    ) -> Option<Self> {
        (stack.is_valid() && position.is_finite() && velocity.is_finite()).then(
            || {
                Self::builder()
                    .stack(stack)
                    .motion(DropMotion::new(position, velocity))
                    .pickup_delay(0.55)
                    .build()
            },
        )
    }

    /// Creates a visual replica and preserves a settled pose for ground-item animation.
    pub fn mirrored(
        stack: ItemStack,
        position: Vec3,
        velocity: Vec3,
    ) -> Option<Self> {
        let mut item = Self::new(stack, position, velocity)?;
        if velocity == Vec3::ZERO {
            item.motion.velocity = None;
        }
        Some(item)
    }

    /// Ejects one item toward the exposed face, with a reproducible sideways impulse.
    pub fn mined(item: Item, cell: IVec3, face: Face) -> Option<Self> {
        let normal = face.normal().as_vec3();
        let seed = cell.x.cast_unsigned().wrapping_mul(73_856_093)
            ^ cell.y.cast_unsigned().wrapping_mul(19_349_663)
            ^ cell.z.cast_unsigned().wrapping_mul(83_492_791);
        let (x, z) = ((seed % 360) as f32).to_radians().sin_cos();
        Self::new(
            ItemStack::new(item, 1),
            cell.as_vec3() + Vec3::splat(0.5) + normal * 0.22,
            Vec3::new(x * 0.8 + normal.x, 3.6, z * 0.8 + normal.z),
        )
    }

    /// Launches from inside the player's body so the first physics sweep also covers close walls.
    pub fn thrown(
        stack: ItemStack,
        origin: Vec3,
        direction: Dir3,
        terrain: &impl SolidQuery,
    ) -> Option<Self> {
        let mut item =
            Self::new(stack, origin, direction * 5.5 + Vec3::Y * 1.4)?;
        let bounds = item.bounds();
        // Missing cells are solid in the terrain view. Its vertical exterior is air,
        // so check the streamable height explicitly before transferring ownership.
        if bounds.min.y < (ChunkPos::MIN_Y * Chunk::SIZE) as f32
            || bounds.max.y > (ChunkPos::MAX_Y * Chunk::SIZE) as f32
            || bounds.collision_cells().any(|cell| {
                terrain.collision_boxes(cell).iter().any(|shape| {
                    bounds.intersects(&shape.translated(cell.as_vec3()))
                })
            })
        {
            tracing::debug!(
                "cannot throw item from obstructed or unavailable position {}",
                origin
            );
            return None;
        }
        item.pickup_delay = 2.;
        Some(item)
    }

    /// Adds the stack to the current game at its simulated position.
    pub fn spawn(self, commands: &mut Commands<'_, '_>) -> Entity {
        commands.spawn(self.bundle()).id()
    }

    /// Initializes the stack transform at its physical center.
    fn bundle(mut self) -> impl Bundle {
        self.wake(Vec3::ZERO);
        (
            self,
            Transform::from_translation(self.position()),
            DespawnOnExit(GameState::InGame),
        )
    }

    /// Returns the owning chunk of the current physical center.
    pub(crate) fn chunk(&self) -> ChunkPos {
        ChunkPos::from_world(self.position().floor().as_ivec3()).0
    }

    /// Current physical center in world coordinates.
    #[must_use]
    pub fn position(&self) -> Vec3 {
        self.motion.position
    }

    /// Current velocity, zero at rest.
    pub fn velocity(&self) -> Vec3 {
        self.motion.velocity()
    }

    /// Seconds left before the stack can be picked up.
    pub(crate) fn pickup_delay(&self) -> f32 {
        self.pickup_delay
    }

    /// The same stack with `delay` seconds left before pickup, as saved.
    pub(crate) fn with_pickup_delay(self, delay: f32) -> Self {
        Self {
            pickup_delay: delay,
            ..self
        }
    }

    /// Contents still owned by the ground entity.
    #[must_use]
    pub fn stack(&self) -> ItemStack {
        self.stack
    }

    /// Whether an approaching player can pick this stack up.
    #[must_use]
    pub fn ready(&self) -> bool {
        self.pickup_delay <= 0. && self.stack.count != 0
    }

    /// Gives a container as much as fits and returns the number of items transferred.
    pub fn collect_into<const N: usize>(
        &mut self,
        bag: &mut Container<N>,
    ) -> u8 {
        self.collect_within(bag, 0..N)
    }

    /// Gives the selected slots as much as fits and returns the number of items transferred.
    pub fn collect_within<const N: usize>(
        &mut self,
        bag: &mut Container<N>,
        cells: std::ops::Range<usize>,
    ) -> u8 {
        if !self.ready() {
            return 0;
        }
        let before = self.stack.count;
        self.stack.count = bag.insert_within(cells, self.stack);
        // A player standing over a full bag need not retry every fixed tick.
        self.pickup_delay = 0.4;
        before - self.stack.count
    }
}

/// Pickup runs after ground motion, merging and their deferred despawns.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, SystemSet)]
pub struct DropStep;

/// Update phase that synchronizes active drops with streamed terrain.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, SystemSet)]
pub struct DropSync;

/// Installs dropped-item physics, merging and chunk ownership.
pub struct DropSimPlugin;

impl Plugin for DropSimPlugin {
    /// Wires fixed-step physics and chunk streaming without loading item models.
    fn build(&self, app: &mut App) {
        app.init_resource::<DropIndex>()
            .init_resource::<GroundStacks>()
            .add_observer(GroundStacks::unregister)
            .init_resource::<DormantDrops>()
            .add_observer(DormantDrops::departed)
            .add_systems(
                OnExit(GameState::InGame),
                // After the chunks leave, whose departure would queue stacks to park.
                DormantDrops::clear.after(ChunkMap::leave),
            )
            .add_systems(
                FixedUpdate,
                (DroppedItem::step, GroundStacks::merge)
                    .chain()
                    .in_set(DropStep)
                    // Ground stacks follow the authoritative simulation.
                    .run_if(not(resource_exists::<crate::RemoteWorld>))
                    .run_if(any_with_component::<DroppedItem>)
                    .run_if(in_state(GameState::InGame)),
            )
            .add_systems(
                Update,
                (DroppedItem::sync_positions, DormantDrops::stream)
                    .chain()
                    .in_set(DropSync)
                    .run_if(not(resource_exists::<crate::RemoteWorld>))
                    .after(StreamingSet::Collect)
                    .run_if(in_state(GameState::InGame)),
            );
    }
}
