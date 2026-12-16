//! Block targeting, breaking and placing.

// Only the visual selection and intent cross the authority boundary.
mod animal;
pub(crate) use animal::AnimalHint;
pub use animal::{AnimalMotion, AnimalTarget, FeedNotice};
mod mining;

pub(crate) use mining::{MinedBlock, Mining};

use crate::inventory::Inventory;
use crate::menu::{MenuBlock, OpenBlockMenu};
use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use bevy::window::{CursorGrabMode, CursorOptions, PrimaryWindow};
use voxel_assets::{Blocks, Items};
use voxel_block::{Aabb, BlockId, BlockState};
use voxel_physics::{Ray, RayHit};
use voxel_world::{PickTarget, ReadVoxels, VoxelReader, VoxelWorld, WorldView};

use crate::hand::{Gesture, Gestures, Hand};
use crate::{
    CameraMode, HotbarSelection, LocalPlayer, Look, PhysicsPos, Player,
};

/// A local player's confirmed edit, whether committed here or acknowledged by the server.
/// Keep the actual material even if the chunk delta has already replaced it with water or air.
#[derive(Clone, Copy, Debug, Eq, Event, PartialEq)]
pub enum BlockCommitted {
    Break { cell: IVec3, state: BlockId },
    Place { cell: IVec3, state: BlockId },
}

/// Player intent awaiting reliable delivery to the authoritative world.
#[derive(Message, Clone, Copy, Debug)]
pub enum RemoteBlockAction {
    /// Use the same reliable order as hotbar selection, without occupying a block ACK.
    FeedAnimal {
        id: u64,
        slot: u8,
        item: u16,
    },
    SelectHotbar {
        slot: u8,
    },
    DropHeld {
        all: bool,
    },
    StartMining {
        cell: IVec3,
        expected: BlockId,
        slot: u8,
    },
    CancelMining,
    FinishMining {
        cell: IVec3,
        expected: BlockId,
    },
    PlaceBlock {
        hit: RayHit,
        direction: Vec3,
        state: BlockId,
        sneaking: bool,
    },
}

/// Routes interaction intents only while the server owns terrain edits.
#[derive(SystemParam)]
pub(crate) struct RemoteActions<'w> {
    remote: Option<Res<'w, voxel_world::RemoteWorld>>,
    actions: MessageWriter<'w, RemoteBlockAction>,
}

/// Keep the ray's owner and dynamic plant bounds for this frame's mining and outline.
/// Ordinary models already own their static bounds in the shared registry.
#[derive(Clone, Copy, Debug, Deref, PartialEq)]
pub struct TargetHit {
    /// The actual intersection, including the owning cell of an overhanging model.
    #[deref]
    pub hit: RayHit,
    /// The layer and state that supplied the hit geometry.
    pub owner: PickTarget,
    plant_bounds: Option<Aabb>,
}

/// The currently aimed model, refreshed after placement and cleared on a successful break.
#[derive(Clone, Copy, Debug, Default, PartialEq, Resource)]
pub struct Target(pub Option<TargetHit>);

impl Target {
    /// How far the player can reach, in blocks.
    pub const REACH: f32 = 5.0;
}

/// Resolves gameplay aim from the interpolated feet independently of the rendering lens.
#[derive(SystemParam)]
pub(crate) struct CurrentAim<'w, 's> {
    players:
        Query<'w, 's, (&'static Transform, &'static Look), With<LocalPlayer>>,
}

impl CurrentAim<'_, '_> {
    /// Build the same eye ray for block selection and a body against empty sky.
    fn ray(&self) -> Option<Ray> {
        let (feet, look) = self.players.single().ok()?;
        Some(Ray {
            origin: feet.translation + Vec3::Y * Player::EYE_HEIGHT,
            dir: look.direction(),
        })
    }

    /// Returns the hit and facing direction from one reach-limited ray through this world view.
    fn pick(&self, world: &WorldView<'_, '_>) -> Option<(TargetHit, Vec3)> {
        let ray = self.ray()?;
        // Carry the winning selection out of the traversal instead of querying the cell again.
        let (hit, pick) = ray.cast_with(Target::REACH, |cell| {
            let pick = world.selection(cell)?;
            Some((pick.bounds, pick))
        })?;
        let plant_bounds = match pick.bounds {
            [bounds] if pick.model.plant.is_some() => Some(*bounds),
            _ => None,
        };
        Some((
            TargetHit {
                hit,
                owner: pick.target,
                plant_bounds,
            },
            ray.dir,
        ))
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
    /// Include the current Shift modifier in remote placement requests.
    fn sneaking(&self) -> bool {
        self.keys
            .any_pressed([KeyCode::ShiftLeft, KeyCode::ShiftRight])
    }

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

    /// Outlines the targeted block, keeping the subdivisions used for picking out of view.
    pub(crate) fn draw(
        target: Res<'_, Target>,
        blocks: Res<'_, Blocks>,
        mut gizmos: Gizmos<'_, '_>,
    ) {
        let Some(hit) = target.0 else {
            return;
        };
        // No terrain lookup here: use the model and pose actually struck by this frame's ray.
        let state = blocks.0.state(hit.owner.state());
        let origin = hit.cell.as_vec3();
        let color = Color::srgb(0.05, 0.05, 0.05);
        const PADDING: f32 = 0.002;
        if state.plant.is_none()
            && state.for_each_model_outline_edge(hit.cell, PADDING, |a, b| {
                gizmos.line(origin + a, origin + b, color);
            })
        {
            return;
        }
        let bounds = hit
            .plant_bounds
            .as_ref()
            .map_or(state.selection.as_slice(), std::slice::from_ref);
        for b in bounds {
            let b = b.translated(origin);
            let size = b.max - b.min + Vec3::splat(2. * PADDING);
            let center = (b.min + b.max) * 0.5;
            gizmos.cube(
                Transform::from_translation(center).with_scale(size),
                color,
            );
        }
    }

    /// Use an interactive target first, then try placing the held block.
    pub(crate) fn place_block(
        clicks: Clicks<'_, '_>,
        mut held: HeldBlock<'_, '_>,
        mut view: PlacementView<'_, '_>,
        mut world: VoxelWorld<'_, '_>,
        mut commands: Commands<'_, '_>,
    ) {
        if !clicks.active() {
            return;
        }
        // Placement still validates the physical host and destination against the current world.
        let picked = view.aim.pick(&world.view());
        // Ordinary right clicks are consumed even by a full animal or the wrong food.
        // Shift explicitly bypasses this branch and preserves normal block interaction.
        if !clicks.sneaking()
            && let Some(animal) =
                view.animals.pick(&view.aim, picked.map(|(hit, _)| hit))
        {
            if !animal.full
                && view.remote.remote.is_some()
                && let Some(item) = held.inventory.selected(&held.selection)
                && view
                    .animals
                    .foods
                    .as_deref()
                    .is_some_and(|foods| foods.accepts(animal.kind, item.id()))
            {
                view.remote.actions.write(RemoteBlockAction::FeedAnimal {
                    id: animal.id,
                    slot: held.selection.index() as u8,
                    item: item.id(),
                });
            }
            return;
        }
        let Some((TargetHit { hit, .. }, direction)) = picked else {
            return;
        };
        let Some(target) = world.block(hit.cell) else {
            return;
        };
        // Remote storage is installed only by the authoritative open acknowledgement.
        if view.remote.remote.is_some()
            && (world.registry().is_chest(target)
                || world.registry().is_furnace(target)
                || world.registry().is_crafting_table(target))
        {
            commands.write_message(crate::RemoteContainerAction::Open {
                cell: hit.cell,
            });
            view.gestures.play(Gesture::Interact, Hand::Main);
            return;
        }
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
            view.gestures.play(Gesture::Interact, Hand::Main);
            return;
        }
        // Using a block consumes the click, including when a body prevents closing it.
        if let Some(state) = world.registry().toggled(target) {
            view.gestures.play(Gesture::Interact, Hand::Main);
            if let Err(err) =
                world.set_block_if(hit.cell, state, |cell, state| {
                    view.accepts(cell, state)
                })
            {
                tracing::debug!("use at {} failed: {}", hit.cell, err);
            }
            return;
        }
        // The main hand places if it can, even when that placement fails; only a main hand
        // with nothing it may place lets the off hand place.
        let Some((hand, item, block)) =
            [Hand::Main, Hand::Off].into_iter().find_map(|hand| {
                let item = held.inventory.held(hand, &held.selection)?;
                Some((hand, item, held.items.0.get(item)?.block?))
            })
        else {
            return;
        };
        // Derive horizontal facing from yaw even when the pitched ray is almost vertical.
        let Ok((_, look)) = view.aim.players.single() else {
            return;
        };
        let horizontal = Quat::from_rotation_y(look.yaw) * Vec3::NEG_Z;
        let Some(placement) =
            world.view().placement(block, hit, direction, horizontal)
        else {
            return;
        };
        if view.remote.remote.is_some() {
            // The authority rebuilds this pose before editing the main or cover plane.
            view.remote.actions.write(RemoteBlockAction::PlaceBlock {
                hit,
                direction,
                state: placement.state,
                sneaking: clicks.sneaking(),
            });
            view.gestures.play(Gesture::Interact, hand);
            return;
        }
        match world.place_if(placement, |cell, state| view.accepts(cell, state))
        {
            Ok(true) => {
                // A placement gesture can also mean use. Only a real edit is a placement.
                commands.trigger(BlockCommitted::Place {
                    cell: placement.cell,
                    state: placement.state,
                });
                let slot = Inventory::hand_slot(hand, &held.selection);
                let removed = held.inventory.slots.take_one(slot);
                debug_assert_eq!(removed, Some(item));
                view.gestures.play(Gesture::Place, hand);
            },
            Ok(false) => {},
            Err(err) => {
                tracing::debug!("place at {} failed: {}", placement.cell, err)
            },
        }
    }
}

/// Physical bodies and the camera direction used to resolve a block placement.
#[derive(SystemParam, typed_builder::TypedBuilder)]
pub(crate) struct PlacementView<'w, 's> {
    players: Query<'w, 's, &'static PhysicsPos, With<Player>>,
    aim: CurrentAim<'w, 's>,
    animals: animal::AnimalTargets<'w, 's>,
    remote: RemoteActions<'w>,
    /// The hand gesture the avatar plays for a placement or a use.
    gestures: Gestures<'w, 's>,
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
pub(crate) struct HeldBlock<'w, 's> {
    inventory: Single<'w, 's, &'static mut Inventory, With<LocalPlayer>>,
    selection: Single<'w, 's, &'static HotbarSelection, With<LocalPlayer>>,
    items: Res<'w, Items>,
}

impl HeldBlock<'_, '_> {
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
