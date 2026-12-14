//! Server-confirmed slot baselines for the visible inventory screen.
use super::{NetSession, possessions::Possessions};
use bevy::prelude::*;
use voxel_inventory::{Container, Furnace, FurnaceTimers};
use voxel_player::{Inventory, LocalPlayer, MenuBlock, RemoteMenuScreen};
use voxel_protocol::{
    ContainerKind, ControlS2C, FurnaceProgress, WireItemStack,
};
use voxel_world::{Chests, Furnaces};

impl NetSession {
    /// A delayed update or close must never apply to a newer screen.
    pub(super) fn menu_event(
        &mut self,
        world: &mut World,
        control: ControlS2C,
    ) -> Result<(), String> {
        match control {
            ControlS2C::ContainerOpened {
                kind,
                cell,
                generation,
                slots,
                furnace,
            } if self.epoch.is_some() => {
                self.open_menu = Some((kind, cell.into(), generation));
                self.container(world, slots, furnace, true)?;
            },
            ControlS2C::ContainerUpdated {
                generation,
                slots,
                furnace,
            } if self.open_menu.is_some_and(|(_, _, g)| g == generation) => {
                self.container(world, slots, furnace, false)?
            },
            ControlS2C::ContainerClosed { generation }
                if self.open_menu.is_some_and(|(_, _, g)| g == generation) =>
            {
                self.clear_container(world);
            },
            _ => {},
        }
        Ok(())
    }

    /// Resolves every stack before replacing any visible container state.
    fn container(
        &self,
        world: &mut World,
        slots: Vec<(u8, WireItemStack)>,
        furnace: Option<FurnaceProgress>,
        opened: bool,
    ) -> Result<(), String> {
        let Some((kind, cell, generation)) = self.open_menu else {
            return Ok(());
        };
        let stacks = slots
            .into_iter()
            .map(|(i, s)| Ok((usize::from(i), Possessions::resolve(world, s)?)))
            .collect::<Result<Vec<_>, String>>()?;
        let block = match kind {
            ContainerKind::Chest => {
                Some(MenuBlock::Chest(world.resource_mut::<Chests>().mirror(
                    cell,
                    generation,
                    stacks.into_iter().collect(),
                )))
            },
            ContainerKind::Furnace => {
                let t = furnace.ok_or("missing furnace timers")?;
                let timers = FurnaceTimers::builder()
                    .lit_time_remaining(t.burn_remaining)
                    .lit_total_time(t.burn_total)
                    .cooking_time_spent(t.cook_progress)
                    .cooking_total_time(t.cook_total)
                    .build();
                Some(MenuBlock::Furnace(
                    world.resource_mut::<Furnaces>().mirror(
                        cell,
                        generation,
                        Furnace::new(stacks.into_iter().collect(), timers),
                    ),
                ))
            },
            ContainerKind::PlayerInventory | ContainerKind::CraftingTable => {
                if let Ok(mut bag) = world
                    .query_filtered::<&mut Inventory, With<LocalPlayer>>()
                    .single_mut(world)
                {
                    bag.crafting = stacks.into_iter().collect();
                }
                (kind == ContainerKind::CraftingTable)
                    .then_some(MenuBlock::CraftingTable(cell))
            },
        };
        if opened {
            world.trigger(RemoteMenuScreen::Open(block));
        }
        Ok(())
    }

    /// Clears the closed grid after settlement has been confirmed by the server.
    pub(super) fn clear_container(&mut self, world: &mut World) {
        let Some((kind, cell, generation)) = self.open_menu.take() else {
            return;
        };
        match kind {
            ContainerKind::Chest => world
                .resource_mut::<Chests>()
                .forget_mirror(cell, generation),
            ContainerKind::Furnace => world
                .resource_mut::<Furnaces>()
                .forget_mirror(cell, generation),
            _ => {},
        }
        if let Ok(mut bag) = world
            .query_filtered::<&mut Inventory, With<LocalPlayer>>()
            .single_mut(world)
        {
            bag.crafting = Container::default();
        }
        world.trigger(RemoteMenuScreen::Close);
    }
}
