//! Active ground stacks and their in-memory streaming lifecycle, plus visual mining debris.
mod debris;
mod index;
mod lighting;
mod merge;
mod motion;
mod render;
mod streaming;

use debris::DebrisModels;
pub use debris::{Debris, MiningDebris};
pub(crate) use index::{DropBin, DropIndex};
pub(crate) use lighting::ChunkIllumination;
use lighting::ItemLight;
pub use lighting::LightFrom;
use merge::GroundStacks;
pub(crate) use merge::MergeSlot;

use bevy::prelude::*;
use voxel_assets::GameState;
use voxel_block::Face;
use voxel_chunk::{Chunk, ChunkPos};
use voxel_inventory::{Container, Item, ItemStack};
use voxel_physics::SolidQuery;
use voxel_render::VoxelMaterials;

use crate::StreamingSet;
use motion::DropMotion;
pub use render::{ItemModels, ItemPose, ItemRenderer, ItemVisual};
pub(crate) use streaming::DormantDrops;

/// One collectible stack. Its simulation position is independent of visual rotation and bobbing.
#[derive(Component, Clone, Copy, Debug)]
#[require(Transform, Visibility)]
#[component(on_insert = DropIndex::inserted, on_discard = DropIndex::discarded)]
pub struct DroppedItem {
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
        (stack.is_valid() && position.is_finite() && velocity.is_finite())
            .then_some(Self {
                stack,
                motion: DropMotion::new(position, velocity),
                pickup_delay: 0.55,
            })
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

    /// Publishes the simulated and rendered positions together when a stack becomes active.
    fn bundle(mut self) -> impl Bundle {
        self.wake(Vec3::ZERO);
        (
            self,
            self.motion.transform(1., 0.),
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
    pub(crate) fn velocity(&self) -> Vec3 {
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

/// Simulates dropped items with optional rendering for headless worlds.
pub struct DroppedItemPlugin;

impl Plugin for DroppedItemPlugin {
    /// Wires fixed physics, chunk streaming and shared item models into the game.
    fn build(&self, app: &mut App) {
        app.init_resource::<DropIndex>()
            .init_resource::<GroundStacks>()
            .add_observer(GroundStacks::unregister)
            .init_resource::<DormantDrops>()
            .add_observer(DormantDrops::departed)
            .init_resource::<ItemModels>()
            .init_resource::<DebrisModels>()
            .add_observer(MiningDebris::scatter)
            .add_systems(
                OnExit(GameState::InGame),
                // After the chunks leave, whose departure would queue stacks to park.
                (DormantDrops::clear, ItemModels::clear, DebrisModels::clear)
                    .after(crate::ChunkMap::leave),
            )
            .add_systems(
                FixedUpdate,
                (DroppedItem::step, GroundStacks::merge)
                    .chain()
                    .in_set(DropStep)
                    .run_if(any_with_component::<DroppedItem>)
                    .run_if(in_state(GameState::InGame)),
            )
            .add_systems(
                Update,
                (
                    Debris::step.run_if(any_with_component::<Debris>),
                    ItemLight::sample
                        .after(StreamingSet::Apply)
                        .after(ItemModels::attach),
                )
                    .chain()
                    .run_if(in_state(GameState::InGame)),
            )
            .add_systems(
                Update,
                (
                    // Publish externally replaced positions during the ordinary animation pass.
                    // The pipe keeps streaming and this snapshot in the same system invocation.
                    DroppedItem::animate.pipe(DormantDrops::stream),
                    ItemModels::attach
                        .run_if(resource_exists::<VoxelMaterials>)
                        .run_if(resource_exists::<Assets<Mesh>>)
                        .run_if(resource_exists::<voxel_assets::Items>),
                )
                    .chain()
                    .after(StreamingSet::Collect)
                    .run_if(in_state(GameState::InGame)),
            );
    }
}
