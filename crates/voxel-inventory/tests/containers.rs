//! Shared inventory rules exercised without a world or an ECS.
use voxel_inventory::{Container, Item, ItemStack, TransferAmount};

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

/// Equal indices belong to distinct inventories, even when their capacities differ.
#[test]
fn transfers_between_matching_slot_numbers_in_both_directions() {
    let mut bag = stocked::<36>(&[(3, 8)]);
    let mut chest = Container::<27>::default();
    assert!(bag.transfer_to(0, &mut chest, 0, TransferAmount::Stack));
    assert_eq!(bag.stack(0), None);
    assert_eq!(
        chest.stack(0),
        Some(ItemStack {
            item: block(3),
            count: 8
        })
    );
    assert!(chest.transfer_to(0, &mut bag, 35, TransferAmount::One));
    assert_eq!(
        chest.stack(0),
        Some(ItemStack {
            item: block(3),
            count: 7
        })
    );
    assert_eq!(
        bag.stack(35),
        Some(ItemStack {
            item: block(3),
            count: 1
        })
    );
}

/// A full target rejects further transfers and overflow stays in its original container.
#[test]
fn cross_container_merge_keeps_the_remainder() {
    let mut bag = stocked::<1>(&[(2, 8)]);
    let mut barrel = stocked::<1>(&[(2, 60)]);
    assert!(bag.transfer_to(0, &mut barrel, 0, TransferAmount::Stack));
    assert!(!bag.transfer_to(0, &mut barrel, 0, TransferAmount::One));
    assert_eq!(
        bag.stack(0),
        Some(ItemStack {
            item: block(2),
            count: 4
        })
    );
    assert_eq!(
        barrel.stack(0),
        Some(ItemStack {
            item: block(2),
            count: 64
        })
    );
}

/// Moving one item never displaces an unlike stack; moving the whole stack swaps both.
#[test]
fn cross_container_swap_preserves_both_stacks() {
    let mut a = stocked::<2>(&[(1, 10)]);
    let mut b = stocked::<3>(&[(2, 5)]);
    let before = (a.stack(0), b.stack(0));
    assert!(!a.transfer_to(0, &mut b, 0, TransferAmount::One));
    assert_eq!((a.stack(0), b.stack(0)), before);
    assert!(a.transfer_to(0, &mut b, 0, TransferAmount::Stack));
    assert_eq!((b.stack(0), a.stack(0)), before);
}

/// Empty sources, invalid endpoints and a drop onto the same cell leave both ends intact.
#[test]
fn invalid_endpoints_are_noops() {
    let mut a = stocked::<2>(&[(4, 3)]);
    let mut b = stocked::<1>(&[(2, 5)]);
    let before = (a.stack(0), b.stack(0));
    assert!(!a.transfer_to(1, &mut b, 0, TransferAmount::Stack));
    assert!(!a.transfer_to(2, &mut b, 0, TransferAmount::Stack));
    assert!(!a.transfer_to(0, &mut b, 1, TransferAmount::Stack));
    assert!(!a.transfer_within(0, 0, TransferAmount::Stack));
    assert!(!a.transfer_within(0, 2, TransferAmount::Stack));
    assert_eq!((a.stack(0), b.stack(0)), before);
    assert!(!Container::<0>::default().collect_one(block(4)));
}

/// Reserving room before a fallible world edit must not add the item until the edit succeeds.
#[test]
fn an_uncommitted_pickup_leaves_the_slot_untouched() {
    let mut bag = stocked::<1>(&[(4, 63)]);
    assert!(bag.reserve_one(block(4)).is_some());
    assert_eq!(
        bag.stack(0),
        Some(ItemStack {
            item: block(4),
            count: 63
        })
    );
    bag.reserve_one(block(4)).unwrap().commit();
    assert!(bag.reserve_one(block(4)).is_none());
    assert_eq!(
        bag.stack(0),
        Some(ItemStack {
            item: block(4),
            count: 64
        })
    );
}

/// Swaps, partial merges and one-at-a-time moves never discard excess items.
#[test]
fn transfers_conserve_partial_stacks() {
    let mut bag = Container::<10>::default();
    for _ in 0..67 {
        bag.collect_one(block(1));
    }
    bag.collect_one(block(2));
    bag.transfer_within(0, 9, TransferAmount::One);
    bag.transfer_within(1, 0, TransferAmount::Stack);
    assert_eq!(bag.stack(0).unwrap().count, 64);
    assert_eq!(bag.stack(1).unwrap().count, 2);
    bag.transfer_within(1, 2, TransferAmount::One);
    assert_eq!(bag.stack(2).unwrap().item, block(2));
    bag.transfer_within(1, 2, TransferAmount::Stack);
    assert_eq!(bag.stack(1).unwrap().item, block(2));
    assert_eq!(bag.stack(2).unwrap().count, 2);
    bag.transfer_within(9, 2, TransferAmount::One);
    assert!(bag.stack(9).is_none());
    assert_eq!(bag.stack(2).unwrap().count, 3);
}

/// Empty or invalid slots cannot be consumed and taking the last item frees the cell.
#[test]
fn taking_items_releases_slots_for_other_kinds() {
    let mut storage = stocked::<1>(&[(5, 2)]);
    assert!(!storage.collect_one(block(0)));
    assert_eq!(storage.take_one(1), None);
    assert_eq!(storage.take_one(0), Some(block(5)));
    assert_eq!(
        storage.stack(0),
        Some(ItemStack {
            item: block(5),
            count: 1
        })
    );
    assert!(!storage.collect_one(block(7)));
    assert_eq!(storage.take_one(0), Some(block(5)));
    assert_eq!(storage.take_one(0), None);
    assert!(storage.collect_one(block(7)));
}

/// Bulk pickup fills an existing stack across an empty slot and returns only the overflow.
#[test]
fn bulk_pickup_conserves_stacks() {
    let mut bag = stocked::<2>(&[(1, 63)]);
    bag.transfer_within(0, 1, TransferAmount::Stack);
    assert_eq!(
        bag.insert(ItemStack {
            item: block(1),
            count: 8
        }),
        0
    );
    assert_eq!(bag.stack(1).unwrap().count, 64);
    assert_eq!(bag.stack(0).unwrap().count, 7);
    assert_eq!(
        bag.insert(ItemStack {
            item: block(1),
            count: 64
        }),
        7
    );
    assert_eq!(bag.stack(0).unwrap().count, 64);
    assert_eq!(
        bag.insert(ItemStack {
            item: block(2),
            count: 1
        }),
        1
    );
}

/// Reservations, single pickups and bulk insertion all pass earlier empty slots to fill partial stacks.
#[test]
fn every_pickup_path_uses_the_same_slot_priority() {
    let mut bag = stocked::<4>(&[(3, 64), (3, 12)]);
    assert!(bag.transfer_within(0, 3, TransferAmount::Stack));
    assert!(bag.transfer_within(3, 2, TransferAmount::One));
    bag.reserve_one(block(3)).unwrap().commit();
    assert!(bag.collect_one(block(3)));
    assert_eq!(
        bag.insert(ItemStack {
            item: block(3),
            count: 64
        }),
        0
    );
    assert!(bag.stack(0).is_none());
    assert_eq!(bag.stack(1).unwrap().count, 64);
    assert_eq!(bag.stack(2).unwrap().count, 15);
    assert_eq!(bag.stack(3).unwrap().count, 63);
}

/// Neither transfer amount can return an item from a depleted source.
#[test]
fn portions_never_exceed_the_source() {
    for count in 0..=64 {
        let source = ItemStack {
            item: block(2),
            count,
        };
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
    assert!((0..3).all(|s| c.stack(s)
        == Some(ItemStack {
            item: PICK,
            count: 1
        })));
    assert_eq!(
        c.insert(ItemStack {
            item: PICK,
            count: 2
        }),
        2
    );
}

/// Dropping a pickaxe onto another neither stacks nor swaps them.
#[test]
fn dropping_a_pickaxe_onto_a_pickaxe_changes_nothing() {
    let mut c = Container::<2>::default();
    assert!(c.collect_one(PICK) && c.collect_one(PICK));
    assert!(!c.transfer_within(0, 1, TransferAmount::Stack));
    assert!(!c.transfer_within(0, 1, TransferAmount::One));
    assert_eq!(
        c.stack(0),
        Some(ItemStack {
            item: PICK,
            count: 1
        })
    );
    assert_eq!(
        c.stack(1),
        Some(ItemStack {
            item: PICK,
            count: 1
        })
    );
}

/// Block items still fill to 64 and report the overflow.
#[test]
fn block_items_still_fill_to_64() {
    let mut c = Container::<1>::default();
    assert_eq!(
        c.insert(ItemStack {
            item: block(3),
            count: 70
        }),
        70
    );
    assert_eq!(
        c.insert(ItemStack {
            item: block(3),
            count: 64
        }),
        0
    );
    assert_eq!(
        c.insert(ItemStack {
            item: block(3),
            count: 6
        }),
        6
    );
}

/// A stack larger than its item allows is not valid anywhere.
#[test]
fn oversized_single_item_stacks_are_invalid() {
    assert!(
        !ItemStack {
            item: PICK,
            count: 2
        }
        .is_valid()
    );
    assert!(
        ItemStack {
            item: PICK,
            count: 1
        }
        .is_valid()
    );
    assert!(
        ItemStack {
            item: PICK,
            count: 1
        }
        .is_full()
    );
}

/// Saved stacks go back into their own slots; invalid stacks and slots past the end are
/// dropped.
#[test]
fn containers_collect_stacks_into_their_slots() {
    let dirt = Item::new(1, 64);
    let pick = Item::new(2, 1);
    let bag: Container<4> = [
        (
            2,
            ItemStack {
                item: dirt,
                count: 5,
            },
        ),
        (
            0,
            ItemStack {
                item: pick,
                count: 1,
            },
        ),
        (
            1,
            ItemStack {
                item: pick,
                count: 3,
            },
        ),
        (
            9,
            ItemStack {
                item: dirt,
                count: 1,
            },
        ),
    ]
    .into_iter()
    .collect();
    assert_eq!(
        bag.stack(0),
        Some(ItemStack {
            item: pick,
            count: 1
        })
    );
    assert_eq!(bag.stack(1), None);
    assert_eq!(
        bag.stack(2),
        Some(ItemStack {
            item: dirt,
            count: 5
        })
    );
    assert_eq!(bag.stack(3), None);
}
