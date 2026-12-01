//! Block targeting, breaking and placing.

use crate::inventory::{Inventory, InventoryFull};
use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use bevy::window::{CursorGrabMode, CursorOptions, PrimaryWindow};
use voxel_block::{BlockId, BlockRegistry, BlockState, TagId};
use voxel_physics::{Ray, RayHit, VoxelCollider};
use voxel_world::{ReadVoxels, VoxelReader, VoxelWorld};

use crate::{CameraMode, HotbarSelection, PhysicsPos, Player, PlayerCamera};

/// The block under the crosshair.
#[derive(Clone, Copy, Debug, Default, PartialEq, Resource)]
pub struct Target(pub Option<RayHit>);

impl Target {
    /// How far the player can reach, in blocks.
    pub const REACH: f32 = 5.0;
}

/// Mouse, target and cursor state for click handling.
#[derive(SystemParam)]
pub(crate) struct Clicks<'w, 's> {
    mouse: Res<'w, ButtonInput<MouseButton>>,
    target: Res<'w, Target>,
    mode: Res<'w, CameraMode>,
    cursor: Query<'w, 's, &'static CursorOptions, With<PrimaryWindow>>,
}

impl Clicks<'_, '_> {
    /// The targeted block if `button` was just clicked while playing
    /// with a captured cursor (the capturing click itself is ignored,
    /// because the cursor is captured only after interaction runs).
    fn clicked(&self, button: MouseButton) -> Option<RayHit> {
        let captured = self
            .cursor
            .iter()
            .next()
            .is_none_or(|c| c.grab_mode != CursorGrabMode::None);
        let active = *self.mode == CameraMode::Player && captured;
        (active && self.mouse.just_pressed(button))
            .then_some(self.target.0)
            .flatten()
    }
}

impl Target {
    /// Casts the view ray from the first-person camera.
    pub(crate) fn update(
        mode: Res<'_, CameraMode>,
        cameras: Query<'_, '_, &GlobalTransform, With<PlayerCamera>>,
        world: VoxelReader<'_, '_>,
        mut target: ResMut<'_, Target>,
    ) {
        let hit = cameras
            .iter()
            .next()
            .filter(|_| *mode == CameraMode::Player)
            .and_then(|eye| {
                let view = world.view();
                let ray = Ray {
                    origin: eye.translation(),
                    dir: eye.forward().into(),
                };
                VoxelCollider::new(&view).raycast(ray, Target::REACH)
            });
        target.set_if_neq(Target(hit));
    }

    /// Outlines the selection boxes of the targeted block.
    pub(crate) fn draw(
        target: Res<'_, Target>,
        world: VoxelReader<'_, '_>,
        mut gizmos: Gizmos<'_, '_>,
    ) {
        let Some(hit) = target.0 else {
            return;
        };
        let Some(id) = world.block(hit.cell) else {
            return;
        };
        for b in &world.registry().state(id).selection {
            let b = b.translated(hit.cell.as_vec3());
            let size = b.max - b.min + Vec3::splat(0.004);
            let center = (b.min + b.max) * 0.5;
            gizmos.cube(
                Transform::from_translation(center).with_scale(size),
                Color::srgb(0.05, 0.05, 0.05),
            );
        }
    }

    /// Reserves stack capacity before removing the cell and collecting its block kind.
    pub(crate) fn break_block(
        clicks: Clicks<'_, '_>,
        mut world: VoxelWorld<'_, '_>,
        mut inventory: ResMut<'_, Inventory>,
        mut full: MessageWriter<'_, InventoryFull>,
    ) {
        let Some(hit) = clicks.clicked(MouseButton::Left) else {
            return;
        };
        let Some(state) =
            world.block(hit.cell).filter(|id| *id != BlockId::AIR)
        else {
            return;
        };
        let kind = world.registry().state(state).block;
        // Reserving only borrows a slot. Notify HUD readers after the world edit commits.
        let Some(pickup) =
            inventory.bypass_change_detection().slots.reserve_one(kind)
        else {
            full.write(InventoryFull);
            return;
        };
        match world.set_block(hit.cell, BlockId::AIR) {
            // The exclusive world borrow keeps the inspected cell stable until this edit.
            Ok(old) if old == state => {
                pickup.commit();
                inventory.set_changed();
            }
            Ok(_) => {}
            Err(err) => {
                tracing::debug!("break at {} failed: {}", hit.cell, err)
            }
        }
    }

    /// Right click places the selected hotbar block against the targeted
    /// face, oriented by the placement rules, unless it would overlap the
    /// player or the cell holds a block other than air or a member of
    /// [`Placement::REPLACEABLE`].
    pub(crate) fn place_block(
        clicks: Clicks<'_, '_>,
        mut held: HeldBlock<'_>,
        players: Query<'_, '_, &PhysicsPos, With<Player>>,
        cameras: Query<'_, '_, &GlobalTransform, With<PlayerCamera>>,
        mut world: VoxelWorld<'_, '_>,
        mut replaceable: Local<'_, Option<Option<TagId>>>,
    ) {
        let Some(hit) = clicks.clicked(MouseButton::Right) else {
            return;
        };
        // Include both the placement and neighboring arms in the same collision check.
        let has_room = |cell: IVec3, state: &BlockState| {
            !players.iter().any(|player| {
                let body = player.body();
                state
                    .collision
                    .iter()
                    .any(|b| b.translated(cell.as_vec3()).intersects(&body))
            })
        };
        // Using a block consumes the click, including when a body prevents closing it.
        if let Some(state) = world
            .block(hit.cell)
            .and_then(|id| world.registry().toggled(id))
        {
            if let Err(err) = world.set_block_if(hit.cell, state, has_room) {
                tracing::debug!("use at {} failed: {}", hit.cell, err);
            }
            return;
        }
        let Some(block) = held.block() else {
            return;
        };
        let look = cameras
            .iter()
            .next()
            .map_or(Vec3::NEG_Z, |c| c.forward().into());
        // Content loads once per run, so the tag lookup is cached on the
        // first click instead of parsing the id on every click.
        let tag = *replaceable.get_or_insert_with(|| {
            Placement::replaceable_tag(world.registry())
        });
        let placement = Placement::new(world.registry(), hit, block, look);
        if placement.blocked(&world, tag) {
            return;
        }
        match world.set_block_if(placement.cell, placement.state, has_room) {
            // Neighbor rules can resolve a requested state back to the one already present.
            Ok(old) if world.block(placement.cell) != Some(old) => {
                let slot = held.selection.index();
                let removed = held.inventory.slots.take_one(slot);
                debug_assert_eq!(removed, Some(block));
            }
            Ok(_) => {}
            Err(err) => {
                tracing::debug!("place at {} failed: {}", placement.cell, err)
            }
        }
    }
}

/// The block in the selected hotbar slot.
#[derive(SystemParam)]
pub(crate) struct HeldBlock<'w> {
    inventory: ResMut<'w, Inventory>,
    selection: Res<'w, HotbarSelection>,
}

impl HeldBlock<'_> {
    /// Block index in the selected slot; `None` for an empty slot.
    fn block(&self) -> Option<u16> {
        self.inventory
            .stack(self.selection.index())
            .map(|s| s.block)
    }
}

/// A block about to be placed: where, and in which state.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Placement {
    /// Cell in front of the clicked face.
    cell: IVec3,
    /// State chosen by the block's placement rules.
    state: BlockId,
}

impl Placement {
    /// Tag of blocks a placement may overwrite (water, plants).
    const REPLACEABLE: &str = "horizon:replaceable";

    /// Placement of `block` against the clicked face of `hit`, oriented
    /// for a player looking along `look`.
    fn new(
        registry: &BlockRegistry,
        hit: RayHit,
        block: u16,
        look: Vec3,
    ) -> Self {
        Self {
            cell: hit.cell + hit.face.normal(),
            state: registry.placement_state(block, hit.face, look),
        }
    }

    /// The [`Placement::REPLACEABLE`] tag of `registry`, if it defines it.
    fn replaceable_tag(registry: &BlockRegistry) -> Option<TagId> {
        Placement::REPLACEABLE
            .parse()
            .ok()
            .and_then(|tag| registry.tag(&tag))
    }

    /// Whether the cell holds a block placement may not overwrite: any
    /// block except air and members of `replaceable`. Without that tag
    /// only air is replaceable.
    fn blocked(
        &self,
        world: &VoxelWorld<'_, '_>,
        replaceable: Option<TagId>,
    ) -> bool {
        let registry = world.registry();
        world.block(self.cell).is_some_and(|id| {
            id != BlockId::AIR
                && !replaceable.is_some_and(|tag| registry.has_tag(id, tag))
        })
    }
}
