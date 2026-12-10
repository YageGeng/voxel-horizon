//! The mouse over an open menu: vanilla clicks, double clicks and left drag, and Mouse Tweaks'
//! drags, each applied to the menu at its place in the window event stream.
use std::time::Duration;

use voxel_inventory::{
    Button, ContainerMenu, ItemStack, MenuSlot, Spread, SpreadPlan,
    TransferAmount,
};

/// What lies under the pointer when a button changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Pointed {
    Slot(MenuSlot),
    /// The panel around and between its slots, where clicks do nothing.
    Frame,
    /// Beyond the panel, where releasing a click throws the carried stack.
    Outside,
}

impl Pointed {
    /// The slot under the pointer, if any.
    pub(super) const fn slot(self) -> Option<MenuSlot> {
        match self {
            Self::Slot(slot) => Some(slot),
            Self::Frame | Self::Outside => None,
        }
    }
}

/// What the held button is doing.
#[derive(Clone, Debug, Default, PartialEq)]
enum Gesture {
    #[default]
    Idle,
    /// Left held after a press with nothing carried: Mouse Tweaks gathers matching stacks onto
    /// what the press picked up, or shift-clicks each slot entered with Shift held.
    Sweep,
    /// Left held while carrying: vanilla even split over the painted slots, with its plan for
    /// display.
    Spread { spread: Spread, plan: SpreadPlan },
    /// Right held while carrying: Mouse Tweaks puts one item into the pressed slot once the
    /// pointer leaves it, and one into each slot entered after; a release that never left is
    /// a plain right click. `origin` is `None` for a press beyond the panel or on its frame.
    Drip {
        origin: Option<MenuSlot>,
        left: bool,
    },
}

/// A press that a second one on the same slot can make a double click.
#[derive(Clone, Copy, Debug, PartialEq, Eq, typed_builder::TypedBuilder)]
struct Press {
    slot: MenuSlot,
    button: Button,
    at: Duration,
    /// What a shift-click moved, of which a shift double click moves the rest.
    #[builder(default)]
    quick_moved: Option<ItemStack>,
}

/// The mouse of an open menu: its held gesture, the slot under it and its last press.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct MenuMouse {
    gesture: Gesture,
    over: Option<MenuSlot>,
    last: Option<Press>,
}

impl MenuMouse {
    /// Vanilla double-click window.
    const DOUBLE_CLICK: Duration = Duration::from_millis(250);

    /// The planned split while a left drag spreads the carried stack.
    pub(super) fn plan(&self) -> Option<&SpreadPlan> {
        match &self.gesture {
            Gesture::Spread { plan, .. } => Some(plan),
            _ => None,
        }
    }

    /// Whether no button gesture holds the pointer, so keys may act on the hovered slot.
    pub(super) fn is_idle(&self) -> bool {
        self.gesture == Gesture::Idle
    }

    /// Drops the held gesture unfinished, as when the window or its layout is lost.
    pub(super) fn cancel(&mut self) {
        self.gesture = Gesture::Idle;
        self.over = None;
    }

    /// Refreshes the planned split against containers that may have changed since painting.
    pub(super) fn replan(&mut self, menu: &ContainerMenu<'_>) {
        if let Gesture::Spread { spread, plan } = &mut self.gesture {
            *plan = menu.plan(spread);
        }
    }

    /// A press of `button` over `pointed` at `at`, like vanilla `mouseClicked`. With an item
    /// carried, a press only starts a gesture, which its release finishes.
    pub(super) fn press(
        &mut self,
        menu: &mut ContainerMenu<'_>,
        button: Button,
        pointed: Pointed,
        shift: bool,
        at: Duration,
    ) {
        // Like vanilla, a held drag ignores the other button.
        if !self.is_idle() {
            return;
        }
        let slot = pointed.slot();
        self.over = slot;
        let repeat = self.last.take().filter(|last| {
            Some(last.slot) == slot
                && last.button == button
                && at.saturating_sub(last.at) < Self::DOUBLE_CLICK
        });
        // What was carried at the press decides what dragging the button does.
        self.gesture = match (button, menu.carried()) {
            (Button::Left, Some(_)) => Gesture::Spread {
                spread: Spread::default(),
                plan: SpreadPlan::default(),
            },
            (Button::Left, None) => Gesture::Sweep,
            (Button::Right, Some(_)) => Gesture::Drip {
                origin: slot,
                left: false,
            },
            (Button::Right, None) => Gesture::Idle,
        };
        let Some(slot) = slot else {
            return;
        };
        let mut quick_moved = None;
        match &mut self.gesture {
            Gesture::Spread { .. }
                if !shift && repeat.is_some() && menu.stack(slot).is_none() =>
            {
                tracing::debug!("double click collects onto {:?}", slot);
                menu.collect(slot);
                self.gesture = Gesture::Idle;
                return;
            },
            Gesture::Spread { spread, plan } => {
                spread.paint(menu, slot);
                *plan = menu.plan(spread);
            },
            Gesture::Drip { .. } => {},
            _ if shift => {
                if let Some(kind) = repeat.and_then(|press| press.quick_moved) {
                    tracing::debug!(
                        "shift double click moves every item {} out of section {}",
                        kind.item.id(),
                        slot.section
                    );
                    menu.quick_move_all(slot.section, kind);
                    return;
                }
                quick_moved = menu.stack(slot);
                menu.quick_move(slot);
            },
            _ => menu.click(slot, button),
        }
        self.last = Some(
            Press::builder()
                .slot(slot)
                .button(button)
                .at(at)
                .quick_moved(quick_moved)
                .build(),
        );
    }

    /// A release of `button` over `pointed`, like vanilla `mouseReleased`: ends the gesture
    /// that button holds. A spread over several slots splits the carried stack; over one or
    /// none, and a drip that never left its slot, it is a plain click, or a shift-click with
    /// Shift held. Returns how much of the carried stack to throw when such a click lands
    /// beyond the panel: all of it for the left button, one for the right.
    pub(super) fn release(
        &mut self,
        menu: &mut ContainerMenu<'_>,
        button: Button,
        pointed: Pointed,
        shift: bool,
    ) -> Option<TransferAmount> {
        let held = match self.gesture {
            Gesture::Idle => return None,
            Gesture::Drip { .. } => Button::Right,
            Gesture::Sweep | Gesture::Spread { .. } => Button::Left,
        };
        if button != held {
            return None;
        }
        let clicked = match std::mem::take(&mut self.gesture) {
            Gesture::Spread { spread, .. } => match (spread.slots(), pointed) {
                (&[slot], _) | (&[], Pointed::Slot(slot)) => {
                    Pointed::Slot(slot)
                },
                (&[], pointed) => pointed,
                _ => {
                    menu.spread(&spread);
                    return None;
                },
            },
            Gesture::Drip {
                left: false,
                origin,
            } => origin.map_or(pointed, Pointed::Slot),
            Gesture::Idle | Gesture::Sweep | Gesture::Drip { .. } => {
                return None;
            },
        };
        match clicked {
            Pointed::Slot(slot) if shift => menu.quick_move(slot),
            Pointed::Slot(slot) => menu.click(slot, button),
            Pointed::Outside => {
                return menu.carried().map(|_| match button {
                    Button::Left => TransferAmount::Stack,
                    Button::Right => TransferAmount::One,
                });
            },
            Pointed::Frame => {},
        }
        None
    }

    /// The pointer moved onto `slot`, or off every slot: a held gesture acts once on each
    /// slot it enters, again when it comes back.
    pub(super) fn moved(
        &mut self,
        menu: &mut ContainerMenu<'_>,
        slot: Option<MenuSlot>,
        shift: bool,
    ) {
        if slot == self.over {
            return;
        }
        self.over = slot;
        // Mouse Tweaks drips into the pressed slot only once the pointer leaves it.
        if let Gesture::Drip { origin, left } = &mut self.gesture
            && !*left
        {
            *left = true;
            if let Some(origin) = *origin {
                menu.drip(origin);
            }
        }
        let Some(slot) = slot else {
            return;
        };
        let held = menu.carried();
        match &mut self.gesture {
            Gesture::Idle => {},
            // Carrying, Shift moves only stacks of the carried kind.
            Gesture::Sweep if shift => {
                if held.is_none_or(|held| {
                    menu.stack(slot)
                        .is_some_and(|stack| stack.stacks_with(held))
                }) {
                    menu.quick_move(slot);
                }
            },
            Gesture::Sweep => menu.gather(slot),
            Gesture::Spread { spread, plan } => {
                if spread.paint(menu, slot) {
                    *plan = menu.plan(spread);
                }
            },
            Gesture::Drip { .. } => menu.drip(slot),
        }
    }
}
