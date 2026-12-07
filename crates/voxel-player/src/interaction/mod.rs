//! Block targeting, breaking and placing.

mod mining;

pub(crate) use mining::{MinedBlock, Mining};

use crate::inventory::Inventory;
use crate::menu::{MenuBlock, OpenBlockMenu};
use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use bevy::window::{CursorGrabMode, CursorOptions, PrimaryWindow};
use voxel_assets::Items;
use voxel_block::{BlockId, BlockState, TagId};
use voxel_inventory::Item;
use voxel_physics::{Ray, RayHit, VoxelCollider};
use voxel_world::{EditError, ReadVoxels, VoxelReader, VoxelWorld, WorldView};

use crate::avatar::{Gesture, Gestures};
use crate::{CameraMode, HotbarSelection, Look, PhysicsPos, Player};

/// The block under the crosshair.
#[derive(Clone, Copy, Debug, Default, PartialEq, Resource)]
pub struct Target(pub Option<RayHit>);

impl Target {
    /// How far the player can reach, in blocks.
    pub const REACH: f32 = 5.0;
}

/// Resolves gameplay aim from the interpolated feet independently of the rendering lens.
#[derive(SystemParam)]
pub(crate) struct CurrentAim<'w, 's> {
    players: Query<'w, 's, (&'static Transform, &'static Look), With<Player>>,
}

impl CurrentAim<'_, '_> {
    /// Returns the hit and facing direction from one reach-limited ray through this world view.
    fn pick(&self, world: &WorldView<'_, '_>) -> Option<(RayHit, Vec3)> {
        let (feet, look) = self.players.single().ok()?;
        let ray = Ray {
            origin: feet.translation + Vec3::Y * Player::EYE_HEIGHT,
            dir: look.direction(),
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

    /// Uses the targeted chest, furnace, crafting table or toggle first, then tries to place
    /// the held block against its face.
    pub(crate) fn place_block(
        clicks: Clicks<'_, '_>,
        mut held: HeldBlock<'_>,
        mut view: PlacementView<'_, '_>,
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
        let Some(target) = world.block(hit.cell) else {
            return;
        };
        let block = if let Some(chest) = world.open_chest(hit.cell) {
            Some(MenuBlock::Chest(chest))
        } else if let Some(furnace) = world.open_furnace(hit.cell) {
            Some(MenuBlock::Furnace(furnace))
        } else {
            world
                .registry()
                .is_crafting_table(target)
                .then_some(MenuBlock::CraftingTable(hit.cell))
        };
        if let Some(block) = block {
            commands.trigger(OpenBlockMenu(block));
            view.gestures.play(Gesture::Interact);
            return;
        }
        // Using a block consumes the click, including when a body prevents closing it.
        if let Some(state) = world.registry().toggled(target) {
            view.gestures.play(Gesture::Interact);
            if let Err(err) =
                world.set_block_if(hit.cell, state, |cell, state| {
                    view.accepts(cell, state)
                })
            {
                tracing::debug!("use at {} failed: {}", hit.cell, err);
            }
            return;
        }
        let Some((item, block)) = held.block() else {
            return;
        };
        // Content loads once per run, so the tag lookup is cached on the
        // first click instead of parsing the id on every click.
        let tag = *replaceable.get_or_insert_with(|| {
            "horizon:replaceable"
                .parse()
                .ok()
                .and_then(|name| world.registry().tag(&name))
        });
        let accepts_placement = |id| {
            id == BlockId::AIR
                || tag.is_some_and(|tag| world.registry().has_tag(id, tag))
        };
        // A selectable plant receives the click itself. A solid face points to the next cell,
        // which must also be loaded and replaceable (including water skipped by the ray).
        let cell = if accepts_placement(target) {
            hit.cell
        } else {
            let Some(next) = hit.cell.checked_add(hit.face.normal()) else {
                return;
            };
            if !world.block(next).is_some_and(accepts_placement) {
                return;
            }
            next
        };
        let state =
            world.registry().placement_state(block, hit.face, direction);
        // A block that attaches, like a torch, tries each side until one holds it.
        let clicked = (cell != hit.cell).then_some(hit.face);
        let candidates =
            world.registry().attachments(state, clicked, direction);
        let placed = candidates
            .into_iter()
            .map(|state| {
                world.set_block_if(cell, state, |cell, state| {
                    view.accepts(cell, state)
                })
            })
            .find(|result| !matches!(result, Err(EditError::Unsupported(_))));
        match placed {
            // Neighbor rules can resolve a requested state back to the one already present.
            Some(Ok(old)) if world.block(cell) != Some(old) => {
                let slot = held.selection.index();
                let removed = held.inventory.slots.take_one(slot);
                debug_assert_eq!(removed, Some(item));
                view.gestures.play(Gesture::Place);
            }
            Some(Ok(_)) => {}
            Some(Err(err)) => {
                tracing::debug!("place at {} failed: {}", cell, err)
            }
            None => {
                tracing::debug!("place at {} failed: nothing holds it", cell)
            }
        }
    }
}

/// Physical bodies and the camera direction used to resolve a block placement.
#[derive(SystemParam)]
pub(crate) struct PlacementView<'w, 's> {
    players: Query<'w, 's, &'static PhysicsPos, With<Player>>,
    aim: CurrentAim<'w, 's>,
    /// The hand gesture the avatar plays for a placement or a use.
    gestures: Gestures<'w>,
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

/// The selected hotbar stack: the block it places and the tool it wears.
#[derive(SystemParam)]
pub(crate) struct HeldBlock<'w> {
    inventory: ResMut<'w, Inventory>,
    selection: Res<'w, HotbarSelection>,
    items: Res<'w, Items>,
}

impl HeldBlock<'_> {
    /// Selected item and the block index it places; `None` for an empty slot and for items,
    /// such as tools, that place nothing.
    fn block(&self) -> Option<(Item, u16)> {
        let item = self.inventory.selected(&self.selection)?;
        Some((item, self.items.0.get(item)?.block?))
    }

    /// Wears the selected tool by one use, as mining a block that takes time to break does
    /// in vanilla; a worn-out tool leaves its slot empty. Items that are not tools do not wear.
    fn wear_tool(&mut self) {
        let slot = self.selection.index();
        let Some(stack) = self.inventory.stack(slot) else {
            return;
        };
        let Some(def) =
            self.items.0.get(stack.item).filter(|d| d.tool.is_some())
        else {
            return;
        };
        if self.inventory.slots.wear(slot, 1) {
            tracing::info!("{} wore out", def.name);
        }
    }
}
