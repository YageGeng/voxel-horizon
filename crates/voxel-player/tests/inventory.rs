//! Survival stack limits, collection priority and slot transfers.
use voxel_player::{Inventory, TransferAmount};

/// Existing stacks take precedence over empty hotbar slots, including stacks in storage.
#[test]
fn collection_fills_existing_stacks_before_empty_slots() {
    let mut bag = Inventory::default();
    assert!(!bag.collect_one(0), "air cannot occupy an inventory slot");
    for _ in 0..63 {
        assert!(bag.collect_one(1));
    }
    bag.transfer(0, 9, TransferAmount::Stack);
    assert!(bag.collect_one(1));
    assert_eq!(bag.stack(9).unwrap().count, 64);
    assert!(bag.stack(0).is_none());
    assert!(bag.collect_one(1));
    assert_eq!(bag.stack(0).unwrap().count, 1);
}

/// Player storage can trade directly with an independently owned container of a different size.
#[test]
fn a_container_transfer_updates_the_players_real_hotbar() {
    let mut bag = Inventory::default();
    let mut storage = voxel_inventory::Container::<27>::default();
    assert!(bag.collect_one(4));
    assert!(storage.collect_one(7));
    assert!(
        bag.slots
            .transfer_to(0, &mut storage, 0, TransferAmount::Stack)
    );
    assert_eq!(bag.stack(0).unwrap().block, 7);
    assert_eq!(storage.stack(0).unwrap().block, 4);
    assert!(storage.transfer_to(
        0,
        &mut bag.slots,
        Inventory::HOTBAR - 1,
        TransferAmount::One
    ));
    assert_eq!(bag.stack(Inventory::HOTBAR - 1).unwrap().block, 4);
    assert!(storage.stack(0).is_none());
}
