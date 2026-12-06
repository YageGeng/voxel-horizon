//! Java's container clicks and Mouse Tweaks gestures over the player's inventory and a chest,
//! laid out like the game's two screens.
use std::num::NonZeroU16;

use voxel_inventory::{
    Button, Container, ContainerMenu, Item, ItemComponents, ItemStack,
    MenuSlot, Route, Section, Spread, TransferAmount,
};

/// The inventory screen: main storage, then the hotbar, each shift-clicking into the other.
const INVENTORY: &[Section] = &[
    Section {
        container: 0,
        cells: 9..36,
        routes: &[Route {
            section: 1,
            reverse: false,
        }],
    },
    Section {
        container: 0,
        cells: 0..9,
        routes: &[Route {
            section: 0,
            reverse: false,
        }],
    },
];

/// The chest screen: the chest sends to the hotbar from the right and then main storage
/// from the bottom, and both send to the chest from its first slot.
const CHEST: &[Section] = &[
    Section {
        container: 1,
        cells: 0..27,
        routes: &[
            Route {
                section: 2,
                reverse: true,
            },
            Route {
                section: 1,
                reverse: true,
            },
        ],
    },
    Section {
        container: 0,
        cells: 9..36,
        routes: &[Route {
            section: 0,
            reverse: false,
        }],
    },
    Section {
        container: 0,
        cells: 0..9,
        routes: &[Route {
            section: 0,
            reverse: false,
        }],
    },
];

/// Sections of the inventory screen.
const MAIN: usize = 0;
const HOTBAR: usize = 1;
/// Sections of the chest screen.
const BOX: usize = 0;
const BOX_MAIN: usize = 1;
const BOX_HOTBAR: usize = 2;

const STONE: Item = Item::new(1, 64);
const DIRT: Item = Item::new(2, 64);

/// `count` stone.
fn stone(count: u8) -> ItemStack {
    ItemStack::new(STONE, count)
}

/// Slot `index` of `section`.
fn at(section: usize, index: usize) -> MenuSlot {
    MenuSlot { section, index }
}

/// A player's bag, a chest and the stack the pointer carries, opened as a menu per action.
#[derive(Default)]
struct Scene {
    bag: Container<36>,
    chest: Container<27>,
    carried: Option<ItemStack>,
}

impl Scene {
    /// The inventory screen over the bag.
    fn inventory(&mut self) -> ContainerMenu<'_> {
        ContainerMenu::new(INVENTORY, &mut self.carried).with(&mut self.bag)
    }

    /// The chest screen over the bag and the chest.
    fn chest(&mut self) -> ContainerMenu<'_> {
        ContainerMenu::new(CHEST, &mut self.carried)
            .with(&mut self.bag)
            .with(&mut self.chest)
    }

    /// A bag holding `stacks` in its slots.
    fn holding(stacks: &[(usize, ItemStack)]) -> Self {
        Self {
            bag: stacks.iter().copied().collect(),
            ..Self::default()
        }
    }

    /// Every item in the bag, the chest and the pointer.
    fn total(&self) -> u32 {
        let cells = (0..36)
            .filter_map(|slot| self.bag.stack(slot))
            .chain((0..27).filter_map(|slot| self.chest.stack(slot)))
            .chain(self.carried);
        cells.map(|stack| u32::from(stack.count)).sum()
    }
}

/// With nothing carried, left takes the stack and right the larger half; carrying, left puts
/// down all and right one, a matching stack tops up to 64, and a different one swaps.
#[test]
fn clicks_pick_up_put_down_top_up_and_swap() {
    let mut scene = Scene::holding(&[(9, stone(7)), (10, stone(60))]);
    let mut menu = scene.inventory();
    menu.click(at(MAIN, 0), Button::Right);
    assert_eq!(
        (menu.stack(at(MAIN, 0)), menu.carried()),
        (Some(stone(3)), Some(stone(4)))
    );
    menu.click(at(MAIN, 2), Button::Right);
    assert_eq!(
        (menu.stack(at(MAIN, 2)), menu.carried()),
        (Some(stone(1)), Some(stone(3)))
    );
    menu.click(at(MAIN, 1), Button::Left);
    assert_eq!(
        (menu.stack(at(MAIN, 1)), menu.carried()),
        (Some(stone(63)), None)
    );
    menu.click(at(MAIN, 1), Button::Left);
    assert_eq!(menu.carried(), Some(stone(63)));
    menu.click(at(MAIN, 0), Button::Left);
    assert_eq!(
        (menu.stack(at(MAIN, 0)), menu.carried()),
        (Some(stone(64)), Some(stone(2)))
    );
    menu.click(at(MAIN, 0), Button::Right);
    assert_eq!(menu.carried(), Some(stone(2)), "a full stack takes nothing");

    let dirt = ItemStack::new(DIRT, 5);
    menu.click(at(MAIN, 3), Button::Left);
    menu.click(at(MAIN, 3), Button::Right);
    assert_eq!(menu.carried(), Some(stone(1)));
    menu.click(at(MAIN, 4), Button::Left);
    drop(menu);
    scene.bag = [(13, dirt), (12, stone(1))].into_iter().collect();
    scene.carried = Some(stone(1));
    let mut menu = scene.inventory();
    menu.click(at(MAIN, 4), Button::Right);
    assert_eq!(
        (menu.stack(at(MAIN, 4)), menu.carried()),
        (Some(stone(1)), Some(dirt))
    );
}

/// In the inventory, a shift-click moves main storage to the hotbar and back, topping up a
/// matching stack before taking the first empty slot, and leaves what does not fit.
#[test]
fn shift_click_tops_up_then_fills_the_first_empty_slot() {
    let mut scene = Scene::holding(&[(9, stone(40)), (4, stone(50))]);
    let mut menu = scene.inventory();
    menu.quick_move(at(MAIN, 0));
    assert_eq!(menu.stack(at(HOTBAR, 4)), Some(stone(64)));
    assert_eq!(menu.stack(at(HOTBAR, 0)), Some(stone(26)));
    assert_eq!(menu.stack(at(MAIN, 0)), None);
    menu.quick_move(at(HOTBAR, 0));
    assert_eq!(menu.stack(at(MAIN, 0)), Some(stone(26)));

    let mut full = Scene {
        bag: (0..36).map(|slot| (slot, stone(64))).collect(),
        chest: [(0, stone(10))].into_iter().collect(),
        carried: None,
    };
    full.chest().quick_move(at(BOX, 0));
    assert_eq!(
        full.chest.stack(0),
        Some(stone(10)),
        "nothing fits, so it stays"
    );
}

/// From a chest, a shift-click fills the hotbar from its right end, then main storage from
/// its last slot; from the player, it fills the chest from its first slot.
#[test]
fn chest_shift_clicks_follow_javas_order() {
    let mut scene = Scene {
        bag: (0..8).map(|slot| (slot, stone(64))).collect(),
        chest: [(0, stone(5)), (1, ItemStack::new(DIRT, 3))]
            .into_iter()
            .collect(),
        carried: None,
    };
    let mut menu = scene.chest();
    menu.quick_move(at(BOX, 0));
    assert_eq!(menu.stack(at(BOX_HOTBAR, 8)), Some(stone(5)));
    menu.quick_move(at(BOX, 1));
    assert_eq!(menu.stack(at(BOX_MAIN, 26)), Some(ItemStack::new(DIRT, 3)));
    menu.quick_move(at(BOX_MAIN, 26));
    assert_eq!(menu.stack(at(BOX, 0)), Some(ItemStack::new(DIRT, 3)));
    menu.quick_move(at(BOX_HOTBAR, 0));
    assert_eq!(menu.stack(at(BOX, 1)), Some(stone(64)));
}

/// A shift double-click moves every matching stack of the clicked section and none of the
/// others.
#[test]
fn shift_double_click_moves_one_sections_matching_stacks() {
    let mut scene = Scene::holding(&[
        (9, stone(3)),
        (20, stone(4)),
        (21, ItemStack::new(DIRT, 1)),
        (0, stone(2)),
    ]);
    let mut menu = scene.chest();
    menu.quick_move_all(BOX_MAIN, stone(1));
    assert_eq!(menu.stack(at(BOX, 0)), Some(stone(7)));
    assert_eq!(menu.stack(at(BOX_MAIN, 12)), Some(ItemStack::new(DIRT, 1)));
    assert_eq!(
        menu.stack(at(BOX_HOTBAR, 0)),
        Some(stone(2)),
        "another section stays"
    );
}

/// A double-click on the emptied slot gathers partial stacks first and full ones last, in menu
/// order, up to a full stack.
#[test]
fn double_click_collects_partial_stacks_before_full_ones() {
    let mut scene =
        Scene::holding(&[(9, stone(64)), (10, stone(20)), (0, stone(30))]);
    scene.carried = Some(stone(10));
    let mut menu = scene.inventory();
    menu.collect(at(MAIN, 1));
    assert_eq!(
        menu.stack(at(MAIN, 1)),
        Some(stone(20)),
        "a filled slot collects nothing"
    );
    menu.collect(at(MAIN, 5));
    assert_eq!(menu.carried(), Some(stone(64)));
    assert_eq!(menu.stack(at(MAIN, 1)), None);
    assert_eq!(menu.stack(at(HOTBAR, 0)), None);
    assert_eq!(menu.stack(at(MAIN, 0)), Some(stone(60)));
}

/// An even split gives each painted slot `carried ÷ slots`, up to a full stack, and keeps the
/// rest carried. Painting skips other items and stops at one slot per carried item.
#[test]
fn left_drag_splits_evenly_and_keeps_the_remainder() {
    let mut scene =
        Scene::holding(&[(10, stone(62)), (11, ItemStack::new(DIRT, 1))]);
    scene.carried = Some(stone(10));
    let mut menu = scene.inventory();
    let mut spread = Spread::default();
    for index in [0, 1, 0, 2] {
        spread.paint(&menu, at(MAIN, index));
    }
    assert!(
        !spread.paint(&menu, at(MAIN, 2)),
        "different items take no share"
    );
    assert_eq!(spread.slots(), &[at(MAIN, 0), at(MAIN, 1)]);
    let plan = menu.plan(&spread);
    assert_eq!(
        plan.slots,
        vec![(at(MAIN, 0), stone(5)), (at(MAIN, 1), stone(64))]
    );
    assert_eq!(plan.carried, Some(stone(3)));
    menu.spread(&spread);
    assert_eq!(menu.stack(at(MAIN, 0)), Some(stone(5)));
    assert_eq!(menu.stack(at(MAIN, 1)), Some(stone(64)));
    assert_eq!(menu.carried(), Some(stone(3)));

    let mut few = Spread::default();
    for index in 3..9 {
        few.paint(&menu, at(MAIN, index));
    }
    assert_eq!(few.slots().len(), 3, "one slot per carried item");
    menu.spread(&few);
    assert_eq!(menu.carried(), None);
}

/// Mouse Tweaks' left drag pulls matching stacks onto the carried one up to a full stack.
#[test]
fn gather_fills_the_carried_stack() {
    let mut scene =
        Scene::holding(&[(9, stone(60)), (10, ItemStack::new(DIRT, 4))]);
    scene.carried = Some(stone(10));
    let mut menu = scene.inventory();
    menu.gather(at(MAIN, 1));
    menu.gather(at(MAIN, 0));
    assert_eq!(menu.carried(), Some(stone(64)));
    assert_eq!(menu.stack(at(MAIN, 0)), Some(stone(6)));
    assert_eq!(menu.stack(at(MAIN, 1)), Some(ItemStack::new(DIRT, 4)));
}

/// The wheel sends one item where a shift-click would and brings one back from there, and
/// does nothing while an item is carried.
#[test]
fn wheel_pushes_and_pulls_one_item() {
    let mut scene =
        Scene::holding(&[(9, stone(5)), (2, stone(3)), (7, stone(1))]);
    let mut menu = scene.inventory();
    menu.push_one(at(MAIN, 0));
    assert_eq!(menu.stack(at(MAIN, 0)), Some(stone(4)));
    assert_eq!(menu.stack(at(HOTBAR, 2)), Some(stone(4)));
    menu.pull_one(at(MAIN, 0));
    assert_eq!(menu.stack(at(MAIN, 0)), Some(stone(5)));
    assert_eq!(
        menu.stack(at(HOTBAR, 7)),
        None,
        "the last matching slot gives first"
    );
    drop(menu);
    scene.carried = Some(ItemStack::new(DIRT, 1));
    let before = scene.bag.clone();
    let mut menu = scene.inventory();
    menu.push_one(at(MAIN, 0));
    menu.pull_one(at(MAIN, 0));
    drop(menu);
    assert_eq!(scene.bag, before);
}

/// A number key swaps the hovered slot with that hotbar slot, only with nothing carried.
#[test]
fn number_keys_swap_with_the_hotbar() {
    let mut scene =
        Scene::holding(&[(9, stone(5)), (3, ItemStack::new(DIRT, 2))]);
    let mut menu = scene.inventory();
    menu.swap(at(MAIN, 0), at(HOTBAR, 3));
    assert_eq!(menu.stack(at(MAIN, 0)), Some(ItemStack::new(DIRT, 2)));
    assert_eq!(menu.stack(at(HOTBAR, 3)), Some(stone(5)));
    menu.click(at(MAIN, 0), Button::Left);
    menu.swap(at(MAIN, 1), at(HOTBAR, 3));
    assert_eq!(menu.stack(at(HOTBAR, 3)), Some(stone(5)));
}

/// Throws take one or the whole stack from a slot with nothing carried, or from the
/// carried stack.
#[test]
fn throws_take_from_a_slot_or_the_carried_stack() {
    let mut scene = Scene::holding(&[(9, stone(5))]);
    let mut menu = scene.inventory();
    assert_eq!(menu.take(at(MAIN, 0), TransferAmount::One), Some(stone(1)));
    menu.click(at(MAIN, 0), Button::Left);
    assert_eq!(menu.take(at(MAIN, 0), TransferAmount::One), None);
    assert_eq!(menu.take_carried(TransferAmount::One), Some(stone(1)));
    assert_eq!(menu.take_carried(TransferAmount::Stack), Some(stone(3)));
    assert_eq!(menu.carried(), None);
}

/// A worn tool keeps its wear through every move and swaps with a new one instead of
/// stacking.
#[test]
fn worn_tools_keep_their_wear() {
    let pick = Item::new(7, 1).with_max_damage(NonZeroU16::new(131));
    let worn = ItemStack {
        components: ItemComponents { damage: 30 },
        ..ItemStack::new(pick, 1)
    };
    let mut scene = Scene::holding(&[(9, worn), (10, ItemStack::new(pick, 1))]);
    let mut menu = scene.inventory();
    menu.click(at(MAIN, 0), Button::Left);
    menu.click(at(MAIN, 1), Button::Left);
    assert_eq!(menu.stack(at(MAIN, 1)), Some(worn));
    assert_eq!(menu.carried(), Some(ItemStack::new(pick, 1)));
    menu.click(at(MAIN, 0), Button::Left);
    menu.quick_move(at(MAIN, 1));
    assert_eq!(menu.stack(at(HOTBAR, 0)), Some(worn));
}

/// A long, deterministic mix of every action across both screens never creates or destroys
/// an item and leaves only valid stacks.
#[test]
fn every_action_conserves_items() {
    let mut scene = Scene::holding(&[
        (0, stone(64)),
        (5, stone(17)),
        (9, ItemStack::new(DIRT, 33)),
        (30, stone(1)),
    ]);
    scene.chest = [(3, ItemStack::new(DIRT, 64)), (26, stone(9))]
        .into_iter()
        .collect();
    let total = scene.total();
    let mut seed = 0x2545_f491_u32;
    let mut next = |bound: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed as usize % bound
    };
    for _ in 0..5000 {
        let (section, index) = (next(3), next(27));
        let slot = at(section, index);
        let mut menu = scene.chest();
        match next(9) {
            0 => menu.click(slot, Button::Left),
            1 => menu.click(slot, Button::Right),
            2 => menu.quick_move(slot),
            3 => menu.collect(slot),
            4 => menu.gather(slot),
            5 => menu.push_one(slot),
            6 => menu.pull_one(slot),
            7 => menu.swap(slot, at(BOX_HOTBAR, next(9))),
            _ => {
                let mut spread = Spread::default();
                for _ in 0..next(6) {
                    spread.paint(&menu, at(next(3), next(27)));
                }
                menu.spread(&spread);
            }
        }
        drop(menu);
        assert_eq!(scene.total(), total);
        let stacks = (0..36)
            .filter_map(|s| scene.bag.stack(s))
            .chain((0..27).filter_map(|s| scene.chest.stack(s)))
            .chain(scene.carried);
        assert!(stacks.into_iter().all(ItemStack::is_valid));
    }
}
