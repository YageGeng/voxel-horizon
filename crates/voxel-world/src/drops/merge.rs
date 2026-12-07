//! Incremental spatial index of stationary or floating, non-full item stacks.
use bevy::prelude::*;
use std::collections::{HashMap, hash_map::Entry};
use voxel_inventory::Item;

use super::DroppedItem;

/// Identifies a stack's current bin. Removing it deregisters the entity on wake, pickup or unload.
#[derive(Component, Clone, Copy, Eq, PartialEq, Hash)]
#[component(immutable)]
pub(crate) struct MergeSlot {
    cell: IVec3,
    item: Item,
}

impl MergeSlot {
    const RADIUS: f32 = 0.75;

    /// Full or flying stacks do not need a merge lookup. Floating stacks never rest, so
    /// they merge while they bob, as vanilla items merge in motion.
    pub(super) fn for_item(item: &DroppedItem) -> Option<Self> {
        ((item.motion.at_rest() || item.motion.floating)
            && item.stack.count > 0
            && !item.stack.is_full())
        .then(|| Self {
            cell: item.position().floor().as_ivec3(),
            item: item.stack.item,
        })
    }

    /// Bins whose cells meet the physical search radius.
    fn neighbors(self, center: Vec3) -> impl Iterator<Item = Self> {
        let lo = (center - Self::RADIUS).floor().as_ivec3();
        let hi = (center + Self::RADIUS).floor().as_ivec3();
        (lo.y..=hi.y).flat_map(move |y| {
            (lo.z..=hi.z).flat_map(move |z| {
                (lo.x..=hi.x).map(move |x| Self {
                    cell: IVec3::new(x, y, z),
                    ..self
                })
            })
        })
    }
}

/// A one-shot archetype filter avoids scanning every indexed stack for change ticks.
#[derive(Component)]
pub(super) struct PendingMerge;

#[derive(Resource, Default)]
pub(super) struct GroundStacks(HashMap<MergeSlot, Vec<Entity>>);

impl GroundStacks {
    /// Removes the old bin membership even on despawn or replacement with a different key.
    pub(super) fn unregister(
        event: On<'_, '_, Discard<MergeSlot>>,
        slots: Query<'_, '_, &MergeSlot>,
        mut bins: ResMut<'_, Self>,
    ) {
        if let Ok(slot) = slots.get(event.entity)
            && let Entry::Occupied(mut entry) = bins.0.entry(*slot)
        {
            entry.get_mut().retain(|&id| id != event.entity);
            if entry.get().is_empty() {
                entry.remove();
            }
        }
    }

    /// Looks up neighbors once when a partial stack settles, moves to a new bin or regains space.
    pub(super) fn merge(
        mut commands: Commands<'_, '_>,
        mut bins: ResMut<'_, Self>,
        arrivals: Query<'_, '_, (Entity, &MergeSlot), With<PendingMerge>>,
        mut drops: Query<'_, '_, &mut DroppedItem>,
    ) {
        for (entity, &slot) in &arrivals {
            let Ok(item) = drops.get(entity) else {
                continue;
            };
            commands.entity(entity).remove::<PendingMerge>();
            let center = item.position();
            let mut remaining = item.stack;
            let initial = remaining.count;
            let delay = item.pickup_delay;
            'search: for key in slot.neighbors(center) {
                if let Some(receivers) = bins.0.get(&key) {
                    for &id in receivers {
                        let Ok(mut receiver) = drops.get_mut(id) else {
                            continue;
                        };
                        if receiver.stack.is_full()
                            || center.distance_squared(receiver.position())
                                > MergeSlot::RADIUS.powi(2)
                        {
                            continue;
                        }
                        receiver.stack.merge(&mut remaining);
                        receiver.pickup_delay =
                            receiver.pickup_delay.max(delay);
                        if receiver.stack.is_full() {
                            commands.entity(id).remove::<MergeSlot>();
                        }
                        if remaining.count == 0 {
                            break 'search;
                        }
                    }
                }
            }
            if remaining.count == 0 {
                commands.entity(entity).despawn();
            } else {
                if remaining.count != initial
                    && let Ok(mut source) = drops.get_mut(entity)
                {
                    source.stack = remaining;
                }
                bins.0.entry(slot).or_default().push(entity);
            }
        }
    }
}
