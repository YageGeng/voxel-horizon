//! Vanilla container clicks and Mouse Tweaks gestures over the player's inventory and a chest,
//! laid out like the game's screens.
use std::num::NonZeroU16;

use voxel_inventory::{
    Button, Container, ContainerMenu, Item, ItemComponents, ItemFilter,
    ItemStack, MenuSlot, QuickMove, Recipe, RecipeBook, Route, Section,
    SectionKind, Spread, TransferAmount,
};

/// Containers in the order every menu borrows them, as in the game.
const BAG: usize = 0;
const GRID: usize = 1;
const CHEST_BOX: usize = 2;

/// The inventory screen: the 2×2 result and grid, main storage, then the hotbar.
const INVENTORY: &[Section] = &[
    Section {
        container: GRID,
        cells: 0..4,
        moves: &[QuickMove::any(&[&[Route::from_end(3), Route::from_end(2)]])],
        kind: SectionKind::Result { width: 2 },
    },
    Section {
        container: GRID,
        cells: 0..4,
        moves: &[QuickMove::any(&[&[
            Route::from_start(2),
            Route::from_start(3),
        ]])],
        kind: SectionKind::Slots(ItemFilter::Any),
    },
    Section {
        container: BAG,
        cells: 9..36,
        moves: &[QuickMove::any(&[&[Route::from_start(3)]])],
        kind: SectionKind::Slots(ItemFilter::Any),
    },
    Section {
        container: BAG,
        cells: 0..9,
        moves: &[QuickMove::any(&[&[Route::from_start(2)]])],
        kind: SectionKind::Slots(ItemFilter::Any),
    },
];

/// The crafting table: like the inventory with a 3×3 grid, and main storage and the hotbar
/// try the grid first.
const TABLE: &[Section] = &[
    Section {
        container: GRID,
        cells: 0..9,
        moves: &[QuickMove::any(&[&[Route::from_end(3), Route::from_end(2)]])],
        kind: SectionKind::Result { width: 3 },
    },
    Section {
        container: GRID,
        cells: 0..9,
        moves: &[QuickMove::any(&[&[
            Route::from_start(2),
            Route::from_start(3),
        ]])],
        kind: SectionKind::Slots(ItemFilter::Any),
    },
    Section {
        container: BAG,
        cells: 9..36,
        moves: &[QuickMove::any(&[
            &[Route::from_start(1)],
            &[Route::from_start(3)],
        ])],
        kind: SectionKind::Slots(ItemFilter::Any),
    },
    Section {
        container: BAG,
        cells: 0..9,
        moves: &[QuickMove::any(&[
            &[Route::from_start(1)],
            &[Route::from_start(2)],
        ])],
        kind: SectionKind::Slots(ItemFilter::Any),
    },
];

/// The chest screen: the chest sends to the hotbar from the right and then main storage
/// from the bottom, and both send to the chest from its first slot.
const CHEST: &[Section] = &[
    Section {
        container: CHEST_BOX,
        cells: 0..27,
        moves: &[QuickMove::any(&[&[Route::from_end(2), Route::from_end(1)]])],
        kind: SectionKind::Slots(ItemFilter::Any),
    },
    Section {
        container: BAG,
        cells: 9..36,
        moves: &[QuickMove::any(&[&[Route::from_start(0)]])],
        kind: SectionKind::Slots(ItemFilter::Any),
    },
    Section {
        container: BAG,
        cells: 0..9,
        moves: &[QuickMove::any(&[&[Route::from_start(0)]])],
        kind: SectionKind::Slots(ItemFilter::Any),
    },
];

/// Sections of the inventory and crafting table screens.
const GRID_CELLS: usize = 1;
const MAIN: usize = 2;
const HOTBAR: usize = 3;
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

/// A player's bag, crafting grid, a chest and the stack the pointer carries, opened as a
/// menu per action.
#[derive(Default)]
struct Scene {
    bag: Container<36>,
    grid: Container<9>,
    chest: Container<27>,
    carried: Option<ItemStack>,
}

impl Scene {
    /// The inventory screen over the bag and the grid, without recipes.
    fn inventory(&mut self) -> ContainerMenu<'_> {
        ContainerMenu::new(INVENTORY, &mut self.carried)
            .with(&mut self.bag)
            .with(&mut self.grid)
    }

    /// The crafting table screen over the bag and the grid, without recipes.
    fn table(&mut self) -> ContainerMenu<'_> {
        ContainerMenu::new(TABLE, &mut self.carried)
            .with(&mut self.bag)
            .with(&mut self.grid)
    }

    /// The chest screen over the bag and the chest.
    fn chest(&mut self) -> ContainerMenu<'_> {
        ContainerMenu::new(CHEST, &mut self.carried)
            .with(&mut self.bag)
            .with(&mut self.grid)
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
        ..Scene::default()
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
fn chest_shift_clicks_follow_vanilla_order() {
    let mut scene = Scene {
        bag: (0..8).map(|slot| (slot, stone(64))).collect(),
        chest: [(0, stone(5)), (1, ItemStack::new(DIRT, 3))]
            .into_iter()
            .collect(),
        ..Scene::default()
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

/// Mouse Tweaks' left drag takes a matching stack onto the carried one only if all of it
/// fits.
#[test]
fn gather_takes_only_whole_matching_stacks() {
    let mut scene = Scene::holding(&[
        (9, stone(60)),
        (10, ItemStack::new(DIRT, 4)),
        (11, stone(54)),
    ]);
    scene.carried = Some(stone(10));
    let mut menu = scene.inventory();
    for index in 0..3 {
        menu.gather(at(MAIN, index));
    }
    assert_eq!(menu.carried(), Some(stone(64)));
    assert_eq!(
        menu.stack(at(MAIN, 0)),
        Some(stone(60)),
        "60 would overflow"
    );
    assert_eq!(menu.stack(at(MAIN, 1)), Some(ItemStack::new(DIRT, 4)));
    assert_eq!(menu.stack(at(MAIN, 2)), None);
}

/// Mouse Tweaks' right drag puts one item into empty and matching slots with room, and never
/// swaps.
#[test]
fn drip_puts_one_item_without_swapping() {
    let mut scene = Scene::holding(&[
        (9, stone(3)),
        (10, ItemStack::new(DIRT, 4)),
        (11, stone(64)),
    ]);
    scene.carried = Some(stone(5));
    let mut menu = scene.inventory();
    for index in 0..4 {
        menu.drip(at(MAIN, index));
    }
    assert_eq!(menu.stack(at(MAIN, 0)), Some(stone(4)));
    assert_eq!(menu.stack(at(MAIN, 1)), Some(ItemStack::new(DIRT, 4)));
    assert_eq!(menu.stack(at(MAIN, 2)), Some(stone(64)));
    assert_eq!(menu.stack(at(MAIN, 3)), Some(stone(1)));
    assert_eq!(menu.carried(), Some(stone(3)));
}

/// Mouse Tweaks' wheel trades across the player's inventory and the other containers: down
/// sends one item onto a matching stack or else the first empty slot across, in menu order;
/// up brings one back from the last matching stack across. A carried stack of the hovered
/// kind blocks it, another kind does not.
#[test]
fn wheel_trades_one_item_across_the_menu() {
    let mut scene = Scene {
        bag: [(9, stone(5)), (0, stone(3))].into_iter().collect(),
        chest: [(4, stone(2)), (20, stone(7))].into_iter().collect(),
        ..Scene::default()
    };
    let mut menu = scene.chest();
    menu.push(at(BOX_MAIN, 0));
    assert_eq!(
        menu.stack(at(BOX, 4)),
        Some(stone(3)),
        "a matching stack first"
    );
    menu.pull(at(BOX_MAIN, 0));
    assert_eq!(
        menu.stack(at(BOX, 20)),
        Some(stone(6)),
        "the last matching stack gives"
    );
    menu.push(at(BOX, 20));
    assert_eq!(
        menu.stack(at(BOX_MAIN, 0)),
        Some(stone(6)),
        "main storage before the hotbar"
    );
    drop(menu);

    // In the inventory, main storage trades with the crafting grid.
    let mut scene = Scene::holding(&[(9, stone(5))]);
    let mut menu = scene.inventory();
    menu.push(at(MAIN, 0));
    assert_eq!(menu.stack(at(GRID_CELLS, 0)), Some(stone(1)));
    menu.pull(at(MAIN, 0));
    assert_eq!(menu.stack(at(MAIN, 0)), Some(stone(5)));
    drop(menu);

    scene.carried = Some(stone(1));
    let before = scene.bag.clone();
    scene.inventory().push(at(MAIN, 0));
    assert_eq!(
        scene.bag, before,
        "a carried stone blocks the wheel over stone"
    );
    scene.carried = Some(ItemStack::new(DIRT, 1));
    scene.inventory().push(at(MAIN, 0));
    assert_eq!(scene.grid.stack(0), Some(stone(1)));
    assert_eq!(scene.carried, Some(ItemStack::new(DIRT, 1)));
}

/// In the crafting table, main storage shift-clicks into the grid even when the hotbar holds
/// a matching stack, and into the hotbar only once the grid takes nothing.
#[test]
fn shift_click_routes_are_tried_in_turn() {
    let mut scene = Scene::holding(&[(9, stone(10)), (0, stone(20))]);
    scene.grid = (0..9)
        .filter(|&cell| cell != 4)
        .map(|cell| (cell, ItemStack::new(DIRT, 64)))
        .collect();
    let mut menu = scene.table();
    menu.quick_move(at(MAIN, 0));
    assert_eq!(menu.stack(at(GRID_CELLS, 4)), Some(stone(10)));
    assert_eq!(menu.stack(at(HOTBAR, 0)), Some(stone(20)));
    drop(menu);
    scene.grid = (0..9)
        .map(|cell| (cell, ItemStack::new(DIRT, 64)))
        .collect();
    scene.bag = [(9, stone(10)), (0, stone(20))].into_iter().collect();
    scene.table().quick_move(at(MAIN, 0));
    assert_eq!(scene.bag.stack(0), Some(stone(30)));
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
        match next(10) {
            0 => menu.click(slot, Button::Left),
            1 => menu.click(slot, Button::Right),
            2 => menu.quick_move(slot),
            3 => menu.collect(slot),
            4 => menu.gather(slot),
            5 => menu.push(slot),
            6 => menu.pull(slot),
            7 => menu.swap(slot, at(BOX_HOTBAR, next(9))),
            8 => menu.drip(slot),
            _ => {
                let mut spread = Spread::default();
                for _ in 0..next(6) {
                    spread.paint(&menu, at(next(3), next(27)));
                }
                menu.spread(&spread);
            },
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

const LOG: Item = Item::new(3, 64);
const PLANKS: Item = Item::new(4, 64);

/// Any log makes four planks.
fn planks_book() -> RecipeBook {
    [
        Recipe::shapeless(vec![LOG.into()], ItemStack::new(PLANKS, 4))
            .expect("one log"),
    ]
    .into_iter()
    .collect()
}

/// `count` planks.
fn planks(count: u8) -> ItemStack {
    ItemStack::new(PLANKS, count)
}

/// The inventory's result slot.
const RESULT: MenuSlot = MenuSlot {
    section: 0,
    index: 0,
};

/// Either button takes the whole batch, using one log; a carried stack takes it only when it is
/// the same item with room for all of it. Nothing is ever put into the result.
#[test]
fn result_clicks_take_whole_batches() {
    let book = planks_book();
    let mut scene = Scene {
        grid: [(3, ItemStack::new(LOG, 3))].into_iter().collect(),
        ..Scene::default()
    };
    let mut menu = scene.inventory().recipes(&book);
    assert_eq!(menu.stack(RESULT), Some(planks(4)));
    menu.click(RESULT, Button::Right);
    assert_eq!(menu.carried(), Some(planks(4)));
    menu.click(RESULT, Button::Left);
    assert_eq!(menu.carried(), Some(planks(8)));
    assert_eq!(menu.stack(at(GRID_CELLS, 3)), Some(ItemStack::new(LOG, 1)));
    drop(menu);

    for held in [planks(62), stone(1)] {
        scene.carried = Some(held);
        scene.inventory().recipes(&book).click(RESULT, Button::Left);
        assert_eq!(scene.carried, Some(held));
        assert_eq!(scene.grid.stack(3), Some(ItemStack::new(LOG, 1)));
    }
    scene.carried = None;
    let mut menu = scene.inventory().recipes(&book);
    menu.click(RESULT, Button::Left);
    assert_eq!(menu.stack(RESULT), None, "the last log is used up");
    menu.click(RESULT, Button::Left);
    assert_eq!(
        menu.carried(),
        Some(planks(4)),
        "nothing is put into the result"
    );
}

/// A shift-click on the result crafts again and again into the hotbar from its right end,
/// until the logs run out or a whole batch no longer fits.
#[test]
fn shift_click_result_crafts_while_whole_batches_fit() {
    let book = planks_book();
    let mut scene = Scene {
        grid: [(0, ItemStack::new(LOG, 5))].into_iter().collect(),
        ..Scene::default()
    };
    scene.inventory().recipes(&book).quick_move(RESULT);
    assert_eq!(scene.bag.stack(8), Some(planks(20)));
    assert_eq!(scene.grid.stack(0), None);

    let mut cramped = Scene {
        bag: (0..36)
            .map(|slot| (slot, if slot == 4 { planks(58) } else { stone(64) }))
            .collect(),
        grid: [(0, ItemStack::new(LOG, 5))].into_iter().collect(),
        ..Scene::default()
    };
    cramped.inventory().recipes(&book).quick_move(RESULT);
    assert_eq!(cramped.bag.stack(4), Some(planks(62)));
    assert_eq!(cramped.grid.stack(0), Some(ItemStack::new(LOG, 4)));
}

/// A number key moves a batch only into an empty hotbar slot; drags, double-clicks and drips
/// never touch the result; a throw takes the whole batch.
#[test]
fn result_swaps_throws_and_refuses_drags() {
    let book = planks_book();
    let mut scene = Scene {
        grid: [(0, ItemStack::new(LOG, 9))].into_iter().collect(),
        ..Scene::default()
    };
    let mut menu = scene.inventory().recipes(&book);
    menu.swap(RESULT, at(HOTBAR, 0));
    assert_eq!(menu.stack(at(HOTBAR, 0)), Some(planks(4)));
    menu.swap(RESULT, at(HOTBAR, 0));
    assert_eq!(
        menu.stack(at(HOTBAR, 0)),
        Some(planks(4)),
        "an occupied slot"
    );
    assert_eq!(menu.take(RESULT, TransferAmount::One), Some(planks(4)));
    assert_eq!(menu.portion(RESULT, TransferAmount::One), Some(planks(4)));
    assert_eq!(menu.stack(at(GRID_CELLS, 0)), Some(ItemStack::new(LOG, 7)));

    menu.click(at(HOTBAR, 0), Button::Left);
    let mut spread = Spread::default();
    assert!(!spread.paint(&menu, RESULT));
    menu.drip(RESULT);
    menu.collect(at(MAIN, 0));
    assert_eq!(menu.carried(), Some(planks(4)));
    assert_eq!(menu.stack(at(GRID_CELLS, 0)), Some(ItemStack::new(LOG, 7)));
}

/// Mouse Tweaks over the result: a left drag with planks crafts one batch onto them if all of
/// it fits; the wheel down with an empty hand crafts a batch into the player's inventory, and
/// with planks in hand either direction crafts onto them.
#[test]
fn mouse_tweaks_craft_from_the_result() {
    let book = planks_book();
    let mut scene = Scene {
        grid: [(0, ItemStack::new(LOG, 9))].into_iter().collect(),
        ..Scene::default()
    };
    let mut menu = scene.inventory().recipes(&book);
    menu.push(RESULT);
    assert_eq!(menu.stack(at(MAIN, 0)), Some(planks(4)));
    menu.pull(RESULT);
    assert_eq!(
        menu.stack(at(GRID_CELLS, 0)),
        Some(ItemStack::new(LOG, 8)),
        "up does nothing"
    );
    menu.click(at(MAIN, 0), Button::Left);
    menu.gather(RESULT);
    menu.pull(RESULT);
    menu.push(RESULT);
    assert_eq!(menu.carried(), Some(planks(16)));
    assert_eq!(menu.stack(at(GRID_CELLS, 0)), Some(ItemStack::new(LOG, 5)));
    drop(menu);
    scene.carried = Some(planks(61));
    scene.inventory().recipes(&book).gather(RESULT);
    assert_eq!(scene.carried, Some(planks(61)), "a batch must fit whole");
}
