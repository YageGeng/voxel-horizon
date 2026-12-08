//! Shared inventory rules exercised without a world or an ECS.
use std::num::NonZeroU16;

use voxel_inventory::{
    Container, Item, ItemComponents, ItemStack, TransferAmount,
};

/// A block item, which stacks to 64.
fn block(id: u16) -> Item {
    Item::new(id, 64)
}

/// Builds a container through its pickup API, in the same order as real drops.
fn stocked<const N: usize>(items: &[(u16, u8)]) -> Container<N> {
    let mut container = Container::default();
    for &(id, count) in items {
        for _ in 0..count {
            assert!(container.collect_one(block(id)));
        }
    }
    container
}

/// A container without slots collects nothing.
#[test]
fn an_empty_container_collects_nothing() {
    assert!(!Container::<0>::default().collect_one(block(4)));
}

/// Empty or invalid slots cannot be consumed and taking the last item frees the cell.
#[test]
fn taking_items_releases_slots_for_other_kinds() {
    let mut storage = stocked::<1>(&[(5, 2)]);
    assert!(!storage.collect_one(block(0)));
    assert_eq!(storage.take_one(1), None);
    assert_eq!(storage.take_one(0), Some(block(5)));
    assert_eq!(storage.stack(0), Some(ItemStack::new(block(5), 1)));
    assert!(!storage.collect_one(block(7)));
    assert_eq!(storage.take_one(0), Some(block(5)));
    assert_eq!(storage.take_one(0), None);
    assert!(storage.collect_one(block(7)));
}

/// Bulk pickup fills an existing stack across an empty slot and returns only the overflow.
#[test]
fn bulk_pickup_conserves_stacks() {
    let mut bag: Container<2> =
        [(1, ItemStack::new(block(1), 63))].into_iter().collect();
    assert_eq!(bag.insert(ItemStack::new(block(1), 8)), 0);
    assert_eq!(bag.stack(1).unwrap().count, 64);
    assert_eq!(bag.stack(0).unwrap().count, 7);
    assert_eq!(bag.insert(ItemStack::new(block(1), 64)), 7);
    assert_eq!(bag.stack(0).unwrap().count, 64);
    assert_eq!(bag.insert(ItemStack::new(block(2), 1)), 1);
}

/// Single pickups and bulk insertion both pass earlier empty slots to fill partial stacks.
#[test]
fn every_pickup_path_uses_the_same_slot_priority() {
    let mut bag: Container<4> = [(1, 12), (2, 1), (3, 63)]
        .into_iter()
        .map(|(slot, count)| (slot, ItemStack::new(block(3), count)))
        .collect();
    assert!(bag.collect_one(block(3)));
    assert!(bag.collect_one(block(3)));
    assert_eq!(bag.insert(ItemStack::new(block(3), 64)), 0);
    assert!(bag.stack(0).is_none());
    assert_eq!(bag.stack(1).unwrap().count, 64);
    assert_eq!(bag.stack(2).unwrap().count, 15);
    assert_eq!(bag.stack(3).unwrap().count, 63);
}

/// Neither transfer amount can return an item from a depleted source.
#[test]
fn portions_never_exceed_the_source() {
    for count in 0..=64 {
        let source = ItemStack::new(block(2), count);
        assert_eq!(TransferAmount::Stack.portion(source), source);
        assert_eq!(
            TransferAmount::One.portion(source),
            ItemStack {
                count: count.min(1),
                ..source
            }
        );
    }
}

/// A pickaxe-like item: one per slot.
const PICK: Item = Item::new(40, 1);

/// Single items fill one slot each and never merge.
#[test]
fn single_item_stacks_never_merge() {
    let mut c = Container::<3>::default();
    assert!(c.collect_one(PICK) && c.collect_one(PICK) && c.collect_one(PICK));
    assert!(!c.collect_one(PICK));
    assert!((0..3).all(|s| c.stack(s) == Some(ItemStack::new(PICK, 1))));
    assert_eq!(c.insert(ItemStack::new(PICK, 2)), 2);
}

/// Block items still fill to 64 and report the overflow.
#[test]
fn block_items_still_fill_to_64() {
    let mut c = Container::<1>::default();
    assert_eq!(c.insert(ItemStack::new(block(3), 70)), 70);
    assert_eq!(c.insert(ItemStack::new(block(3), 64)), 0);
    assert_eq!(c.insert(ItemStack::new(block(3), 6)), 6);
}

/// A stack larger than its item allows is not valid anywhere.
#[test]
fn oversized_single_item_stacks_are_invalid() {
    assert!(!ItemStack::new(PICK, 2).is_valid());
    assert!(ItemStack::new(PICK, 1).is_valid());
    assert!(ItemStack::new(PICK, 1).is_full());
}

/// Saved stacks go back into their own slots; invalid stacks and slots past the end are
/// dropped.
#[test]
fn containers_collect_stacks_into_their_slots() {
    let dirt = Item::new(1, 64);
    let pick = Item::new(2, 1);
    let bag: Container<4> = [
        (2, ItemStack::new(dirt, 5)),
        (0, ItemStack::new(pick, 1)),
        (1, ItemStack::new(pick, 3)),
        (9, ItemStack::new(dirt, 1)),
    ]
    .into_iter()
    .collect();
    assert_eq!(bag.stack(0), Some(ItemStack::new(pick, 1)));
    assert_eq!(bag.stack(1), None);
    assert_eq!(bag.stack(2), Some(ItemStack::new(dirt, 5)));
    assert_eq!(bag.stack(3), None);
}

/// `count` of `item` worn by `damage` uses.
fn worn(item: Item, count: u8, damage: u16) -> ItemStack {
    ItemStack {
        components: ItemComponents { damage },
        ..ItemStack::new(item, count)
    }
}

/// Like vanilla `isSameItemSameComponents`, only equal wear stacks: a differently worn stack
/// takes a new slot keeping its wear.
#[test]
fn stacks_with_different_wear_stay_apart() {
    // Stackable and damageable, which the registry forbids, to reach the merge rule at all.
    let item = Item::new(9, 64).with_max_damage(NonZeroU16::new(10));
    let mut bag = Container::<2>::default();
    assert_eq!(bag.insert(worn(item, 2, 3)), 0);
    assert_eq!(bag.insert(ItemStack::new(item, 2)), 0);
    assert_eq!(bag.insert(worn(item, 1, 3)), 0);
    assert_eq!(bag.stack(0), Some(worn(item, 3, 3)));
    assert_eq!(bag.stack(1), Some(ItemStack::new(item, 2)));
    assert_eq!(bag.insert(worn(item, 1, 4)), 1, "no slot holds this wear");
}

/// A tool wears one use at a time and leaves its slot on the last; items that do not wear
/// out stay as they are, and a stack can never be worn to its limit or wear without one.
#[test]
fn wear_breaks_a_tool_at_its_limit() {
    let pick = Item::new(7, 1).with_max_damage(NonZeroU16::new(2));
    let mut bag = Container::<2>::default();
    assert!(bag.collect_one(pick));
    assert!(bag.collect_one(block(1)));
    assert!(!bag.wear(0, 1));
    assert_eq!(bag.stack(0), Some(worn(pick, 1, 1)));
    assert!(bag.wear(0, 1));
    assert_eq!(bag.stack(0), None);
    assert!(!bag.wear(1, 1));
    assert_eq!(bag.stack(1), Some(ItemStack::new(block(1), 1)));
    assert!(!bag.wear(0, 1), "an empty slot has nothing to break");

    assert!(worn(pick, 1, 1).is_valid());
    assert!(!worn(pick, 1, 2).is_valid());
    assert!(!worn(block(1), 1, 1).is_valid());
}

/// Inserting within a range fills only those cells, even when a matching partial stack sits
/// outside it.
#[test]
fn insert_within_leaves_other_cells_alone() {
    let mut bag: Container<3> =
        [(2, ItemStack::new(block(1), 5))].into_iter().collect();
    assert_eq!(bag.insert_within(0..2, ItemStack::new(block(1), 3)), 0);
    assert_eq!(bag.stack(2), Some(ItemStack::new(block(1), 5)));
    assert_eq!(bag.stack(0), Some(ItemStack::new(block(1), 3)));
}
