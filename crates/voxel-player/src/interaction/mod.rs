//! Block targeting, breaking and placing.

mod mining;

pub(crate) use mining::{MinedBlock, Mining};

use crate::inventory::Inventory;
use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use bevy::transform::helper::TransformHelper;
use bevy::window::{CursorGrabMode, CursorOptions, PrimaryWindow};
use voxel_block::{BlockId, BlockRegistry, BlockState, TagId};
use voxel_physics::{Ray, RayHit, VoxelCollider};
use voxel_world::{ReadVoxels, VoxelReader, VoxelWorld, WorldView};

use crate::{CameraMode, HotbarSelection, PhysicsPos, Player, PlayerCamera};

/// The block under the crosshair.
#[derive(Clone, Copy, Debug, Default, PartialEq, Resource)]
pub struct Target(pub Option<RayHit>);

impl Target {
    /// How far the player can reach, in blocks.
    pub const REACH: f32 = 5.0;
}

/// Resolves the first-person eye from current local transforms, before PostUpdate propagation.
#[derive(SystemParam)]
pub(crate) struct CurrentAim<'w, 's> {
    cameras: Query<'w, 's, Entity, With<PlayerCamera>>,
    transforms: TransformHelper<'w, 's>,
}

impl CurrentAim<'_, '_> {
    /// Returns the hit and facing direction from one reach-limited ray through this world view.
    fn pick(&self, world: &WorldView<'_, '_>) -> Option<(RayHit, Vec3)> {
        let camera = self.cameras.single().ok()?;
        let eye = self.transforms.compute_global_transform(camera).ok()?;
        let ray = Ray {
            origin: eye.translation(),
            dir: eye.forward().into(),
        };
        let hit = VoxelCollider::new(world).raycast(ray, Target::REACH)?;
        Some((hit, ray.dir))
    }
}

/// Mouse, target and cursor state for click handling.
#[derive(SystemParam)]
pub(crate) struct Clicks<'w, 's> {
    mouse: Res<'w, ButtonInput<MouseButton>>,
    keys: Res<'w, ButtonInput<KeyCode>>,
    target: Res<'w, Target>,
    menu: Res<'w, crate::menu::InventoryMenu>,
    mode: Res<'w, CameraMode>,
    cursor: Query<
        'w,
        's,
        (&'static CursorOptions, &'static Window),
        With<PrimaryWindow>,
    >,
}

impl Clicks<'_, '_> {
    /// Headless simulations have no window; windowed input requires a focused, captured cursor.
    fn active(&self) -> bool {
        self.menu.accepts_game_input()
            && *self.mode == CameraMode::Player
            && !self.keys.just_pressed(KeyCode::Escape)
            && self.cursor.iter().next().is_none_or(|(cursor, window)| {
                window.focused && cursor.grab_mode != CursorGrabMode::None
            })
    }
}

impl Target {
    /// Casts the view ray from the first-person camera.
    pub(crate) fn update(
        mode: Res<'_, CameraMode>,
        aim: CurrentAim<'_, '_>,
        world: VoxelReader<'_, '_>,
        mut target: ResMut<'_, Target>,
    ) {
        let hit = if *mode == CameraMode::Player {
            aim.pick(&world.view()).map(|(hit, _)| hit)
        } else {
            None
        };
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

    /// Uses the targeted chest or toggle first, then tries to place the held block against its face.
    pub(crate) fn place_block(
        clicks: Clicks<'_, '_>,
        mut held: HeldBlock<'_>,
        view: PlacementView<'_, '_>,
        mut world: VoxelWorld<'_, '_>,
        mut replaceable: Local<'_, Option<Option<TagId>>>,
        mut commands: Commands<'_, '_>,
    ) {
        if !clicks.active() {
            return;
        }
        let Some((hit, direction)) = view.aim.pick(&world.view()) else {
            return;
        };
        if let Some(chest) = world.open_chest(hit.cell) {
            commands.trigger(crate::menu::OpenChest(chest));
            return;
        }
        // Using a block consumes the click, including when a body prevents closing it.
        if let Some(state) = world
            .block(hit.cell)
            .and_then(|id| world.registry().toggled(id))
        {
            if let Err(err) =
                world.set_block_if(hit.cell, state, |cell, state| {
                    view.accepts(cell, state)
                })
            {
                tracing::debug!("use at {} failed: {}", hit.cell, err);
            }
            return;
        }
        let Some(block) = held.block() else {
            return;
        };
        // Content loads once per run, so the tag lookup is cached on the
        // first click instead of parsing the id on every click.
        let tag = *replaceable.get_or_insert_with(|| {
            Placement::replaceable_tag(world.registry())
        });
        let placement = Placement::new(world.registry(), hit, block, direction);
        if placement.blocked(&world, tag) {
            return;
        }
        match world.set_block_if(
            placement.cell,
            placement.state,
            |cell, state| view.accepts(cell, state),
        ) {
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

/// Physical bodies and the camera direction used to resolve a block placement.
#[derive(SystemParam)]
pub(crate) struct PlacementView<'w, 's> {
    players: Query<'w, 's, &'static PhysicsPos, With<Player>>,
    aim: CurrentAim<'w, 's>,
}

impl PlacementView<'_, '_> {
    /// Applies the same collision check to the placed block and any neighboring shapes it changes.
    fn accepts(&self, cell: IVec3, state: &BlockState) -> bool {
        !self
            .players
            .iter()
            .any(|player| player.overlaps_block(cell, state))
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
