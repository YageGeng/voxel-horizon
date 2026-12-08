//! Survival stack limits and collection priority.
use voxel_player::{Inventory, Item, ItemStack};

/// Existing stacks take precedence over empty hotbar slots, including stacks in storage.
#[test]
fn collection_fills_existing_stacks_before_empty_slots() {
    let mut bag = Inventory::default();
    assert!(
        !bag.collect_one(Item::new(0, 64)),
        "air cannot occupy an inventory slot"
    );
    bag.slots = [(9, ItemStack::new(Item::new(1, 64), 63))]
        .into_iter()
        .collect();
    assert!(bag.collect_one(Item::new(1, 64)));
    assert_eq!(bag.stack(9).unwrap().count, 64);
    assert!(bag.stack(0).is_none());
    assert!(bag.collect_one(Item::new(1, 64)));
    assert_eq!(bag.stack(0).unwrap().count, 1);
}

/// Collection never tops up the off hand, even with the same item and a full bag.
#[test]
fn collection_skips_the_offhand() {
    let stone = Item::new(1, 64);
    let mut bag = Inventory {
        slots: (0..Inventory::OFFHAND)
            .map(|cell| (cell, ItemStack::new(Item::new(2, 64), 64)))
            .chain([(Inventory::OFFHAND, ItemStack::new(stone, 1))])
            .collect(),
        ..Inventory::default()
    };
    assert!(!bag.collect_one(stone));
    assert_eq!(
        bag.stack(Inventory::OFFHAND),
        Some(ItemStack::new(stone, 1))
    );
}
