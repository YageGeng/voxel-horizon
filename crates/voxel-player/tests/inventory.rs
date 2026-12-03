//! Survival stack limits, collection priority and slot transfers.
use voxel_player::Item;
use voxel_player::{Inventory, TransferAmount};

/// Existing stacks take precedence over empty hotbar slots, including stacks in storage.
#[test]
fn collection_fills_existing_stacks_before_empty_slots() {
    let mut bag = Inventory::default();
    assert!(
        !bag.collect_one(Item::new(0, 64)),
        "air cannot occupy an inventory slot"
    );
    for _ in 0..63 {
        assert!(bag.collect_one(Item::new(1, 64)));
    }
    bag.transfer(0, 9, TransferAmount::Stack);
    assert!(bag.collect_one(Item::new(1, 64)));
    assert_eq!(bag.stack(9).unwrap().count, 64);
    assert!(bag.stack(0).is_none());
    assert!(bag.collect_one(Item::new(1, 64)));
    assert_eq!(bag.stack(0).unwrap().count, 1);
}

/// Player storage can trade directly with an independently owned container of a different size.
#[test]
fn a_container_transfer_updates_the_players_real_hotbar() {
    let mut bag = Inventory::default();
    let mut storage = voxel_inventory::Container::<27>::default();
    assert!(bag.collect_one(Item::new(4, 64)));
    assert!(storage.collect_one(Item::new(7, 64)));
    assert!(
        bag.slots
            .transfer_to(0, &mut storage, 0, TransferAmount::Stack)
    );
    assert_eq!(bag.stack(0).unwrap().item.id(), 7);
    assert_eq!(storage.stack(0).unwrap().item.id(), 4);
    assert!(storage.transfer_to(
        0,
        &mut bag.slots,
        Inventory::HOTBAR - 1,
        TransferAmount::One
    ));
    assert_eq!(bag.stack(Inventory::HOTBAR - 1).unwrap().item.id(), 4);
    assert!(storage.stack(0).is_none());
}
