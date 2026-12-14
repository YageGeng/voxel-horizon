//! Ordered server transactions over the same slot filters and recipe routes as the HUD.

use crate::ServerPlayer;
use bevy::prelude::*;
use voxel_inventory::{
    Button, ContainerKind, ContainerMenu, ContainerOp, ContainerSlot,
    ItemStack, RecipeBook, TransferAmount,
};
use voxel_protocol::{ControlS2C, FurnaceProgress, WireItemStack};
use voxel_world::{BlockEntityId, DroppedItem, ReadVoxels, VoxelWorld};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum OpenMenu {
    PlayerInventory,
    Chest(BlockEntityId),
    Furnace(BlockEntityId),
    CraftingTable(IVec3),
}

impl OpenMenu {
    /// Resolves a physical menu from authoritative terrain and eye position.
    pub(crate) fn open(
        world: &mut VoxelWorld<'_, '_>,
        player: &ServerPlayer,
        cell: IVec3,
    ) -> Option<Self> {
        if !player.reaches(cell) {
            return None;
        }
        let state = world.block(cell)?;
        if world.registry().is_crafting_table(state) {
            return Some(Self::CraftingTable(cell));
        }
        world
            .open_chest(cell)
            .map(Self::Chest)
            .or_else(|| world.open_furnace(cell).map(Self::Furnace))
    }

    /// Identifies the screen and the exact installation it currently addresses.
    fn identity(self) -> (ContainerKind, IVec3, u64) {
        match self {
            Self::PlayerInventory => {
                (ContainerKind::PlayerInventory, IVec3::ZERO, 0)
            },
            Self::Chest(id) => {
                (ContainerKind::Chest, id.cell(), id.generation())
            },
            Self::Furnace(id) => {
                (ContainerKind::Furnace, id.cell(), id.generation())
            },
            Self::CraftingTable(cell) => {
                (ContainerKind::CraftingTable, cell, 0)
            },
        }
    }

    /// Checks current reach, loaded block kind and installation generation together.
    pub(crate) fn valid(
        self,
        world: &VoxelWorld<'_, '_>,
        player: &ServerPlayer,
    ) -> bool {
        let (_, cell, _) = self.identity();
        if self == Self::PlayerInventory {
            return true;
        }
        player.reaches(cell)
            && world.block(cell).is_some_and(|state| match self {
                Self::Chest(id) => {
                    world.registry().is_chest(state)
                        && world.chest(id).is_some()
                },
                Self::Furnace(id) => {
                    world.registry().is_furnace(state)
                        && world.furnace(id).is_some()
                },
                Self::CraftingTable(_) => {
                    world.registry().is_crafting_table(state)
                },
                Self::PlayerInventory => true,
            })
    }

    /// Builds a complete slot baseline, including empty slots by omission.
    pub(crate) fn frame(
        self,
        world: &VoxelWorld<'_, '_>,
        player: &ServerPlayer,
        opened: bool,
    ) -> Option<ControlS2C> {
        let (kind, cell, generation) = self.identity();
        let (cells, furnace): (&[Option<ItemStack>], _) = match self {
            Self::Chest(id) => (world.chest(id)?.as_ref(), None),
            Self::Furnace(id) => {
                let f = world.furnace(id)?;
                let t = f.timers;
                (
                    f.slots.as_ref(),
                    Some(
                        FurnaceProgress::builder()
                            .burn_remaining(t.lit_time_remaining)
                            .burn_total(t.lit_total_time)
                            .cook_progress(t.cooking_time_spent)
                            .cook_total(t.cooking_total_time)
                            .build(),
                    ),
                )
            },
            _ => (player.grid.as_ref(), None),
        };
        let slots = cells
            .iter()
            .enumerate()
            .filter_map(|(i, s)| s.map(|s| (i as u8, WireItemStack::from(s))))
            .collect();
        Some(if opened {
            ControlS2C::ContainerOpened {
                kind,
                cell: cell.to_array(),
                generation,
                slots,
                furnace,
            }
        } else {
            ControlS2C::ContainerUpdated {
                generation,
                slots,
                furnace,
            }
        })
    }

    /// Executes one operation while holding all involved inventories exclusively.
    pub(crate) fn apply(
        self,
        world: &mut VoxelWorld<'_, '_>,
        player: &mut ServerPlayer,
        recipes: &RecipeBook,
        op: ContainerOp,
        commands: &mut Commands<'_, '_>,
    ) {
        let kind = self.identity().0;
        let menu =
            ContainerMenu::new(kind.layout().sections, &mut player.carried)
                .with(&mut player.inventory)
                .with(&mut player.grid)
                .recipes(recipes);
        let mut menu = match self {
            Self::Chest(id) => {
                let Some(c) = world.chest_mut(id) else { return };
                menu.with(c)
            },
            Self::Furnace(id) => {
                let Some(f) = world.furnace_mut(id) else {
                    return;
                };
                menu.with(&mut f.slots)
            },
            _ => menu,
        };
        match op {
            ContainerOp::Click(s) | ContainerOp::Half(s) => {
                if let Some(slot) = kind.slot(s) {
                    menu.click(
                        slot,
                        if matches!(op, ContainerOp::Half(_)) {
                            Button::Right
                        } else {
                            Button::Left
                        },
                    );
                }
            },
            ContainerOp::Swap(ContainerSlot::Carried, s)
            | ContainerOp::Swap(s, ContainerSlot::Carried) => {
                if let Some(slot) = kind.slot(s) {
                    menu.swap_carried(slot);
                }
            },
            ContainerOp::Swap(a, b) => {
                if let (Some(a), Some(b)) = (kind.slot(a), kind.slot(b)) {
                    menu.swap(a, b);
                }
            },
            ContainerOp::QuickMove(s) => {
                if let Some(slot) = kind.slot(s) {
                    menu.quick_move(slot);
                }
            },
            ContainerOp::Craft { all } => {
                if let Some(slot) = kind.slot(ContainerSlot::CraftingOutput) {
                    if all {
                        menu.quick_move(slot);
                    } else {
                        menu.click(slot, Button::Left);
                    }
                }
            },
            ContainerOp::DropCarried { all } => {
                let amount = if all {
                    TransferAmount::Stack
                } else {
                    TransferAmount::One
                };
                if let Some(drop) = menu.carried().and_then(|stack| {
                    DroppedItem::new(
                        amount.portion(stack),
                        player.motion.position,
                        Vec3::ZERO,
                    )
                }) {
                    menu.take_carried(amount);
                    drop.spawn(commands);
                }
            },
        }
    }
}

impl ServerPlayer {
    /// Place returned stacks in storage without replacing the equipped offhand.
    pub(crate) fn give(
        &mut self,
        stack: ItemStack,
        commands: &mut Commands<'_, '_>,
    ) {
        let rest = self
            .inventory
            .insert_within(0..voxel_inventory::OFFHAND, stack);
        if let Some(drop) = stack
            .with_count(rest)
            .and_then(|s| DroppedItem::new(s, self.motion.position, Vec3::ZERO))
        {
            drop.spawn(commands);
        }
    }

    /// Returns cursor and private grid items once, spawning overflow at the owner's feet.
    pub(crate) fn close_menu(
        &mut self,
        commands: &mut Commands<'_, '_>,
    ) -> Option<ControlS2C> {
        let menu = self.menu.take()?;
        let grid = std::mem::take(&mut self.grid);
        for stack in self
            .carried
            .take()
            .into_iter()
            .chain(grid.as_ref().iter().flatten().copied())
        {
            // Return items to storage and drop any overflow at the player.
            self.give(stack, commands);
        }
        Some(ControlS2C::ContainerClosed {
            generation: menu.identity().2,
        })
    }
}
