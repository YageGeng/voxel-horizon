//! Session-local storage for stacks in unloaded chunks.
use bevy::ecs::system::SystemParam;
use bevy::platform::collections::{HashMap, HashSet};
use bevy::prelude::*;
use voxel_chunk::ChunkPos;
use voxel_physics::VoxelCollider;

use super::{DropBin, DropIndex, DroppedItem, MergeSlot};
use crate::{ChunkCoord, ChunkData, ReadVoxels, VoxelReader, WorldView};

/// Stacks of unloaded chunks, waiting for their chunk to load again.
#[derive(Resource, Default)]
pub(crate) struct DormantDrops {
    parked: HashMap<ChunkPos, Vec<DroppedItem>>,
    departures: HashSet<ChunkPos>,
    unknown_departure: bool,
}

/// Reuses candidate storage across streaming batches, including overlapping chunk borders.
#[derive(Default)]
struct StreamCandidates {
    arrivals: HashSet<ChunkPos>,
    bins: HashSet<DropBin>,
    items: Vec<Entity>,
}

#[derive(SystemParam)]
pub(super) struct StreamDrops<'w, 's> {
    index: ResMut<'w, DropIndex>,
    active: Query<
        'w,
        's,
        (&'static mut DroppedItem, Option<&'static mut Transform>),
    >,
    scratch: Local<'s, StreamCandidates>,
}

impl DormantDrops {
    /// Every parked stack, for saving.
    pub(crate) fn parked(&self) -> impl Iterator<Item = &DroppedItem> {
        self.parked.values().flatten()
    }

    /// Parks a saved stack until its chunk loads.
    pub(crate) fn park_saved(&mut self, item: DroppedItem) {
        self.parked.entry(item.chunk()).or_default().push(item);
    }

    /// Captures the departing coordinate before its chunk entity or data disappears.
    pub(super) fn departed(
        event: On<'_, '_, Remove<ChunkData>>,
        remote: Option<Res<'_, crate::RemoteWorld>>,
        coords: Query<'_, '_, &ChunkCoord>,
        mut storage: ResMut<'_, Self>,
    ) {
        // A mirror never parks ground stacks when terrain leaves interest.
        if remote.is_some() {
            return;
        }
        if let Ok(coord) = coords.get(event.entity) {
            storage.departures.insert(coord.0);
        } else {
            // A standalone world can populate ChunkMap without attaching ChunkCoord.
            storage.unknown_departure = true;
        }
    }

    /// Parks only the occupants of chunks whose terrain is still absent after command playback.
    fn park(
        &mut self,
        view: &WorldView<'_, '_>,
        drops: &StreamDrops<'_, '_>,
        commands: &mut Commands<'_, '_>,
    ) {
        if std::mem::take(&mut self.unknown_departure) {
            self.departures.extend(drops.index.occupied_chunks());
        }
        self.departures.retain(|&pos| view.chunk(pos).is_none());
        for &pos in &self.departures {
            for id in drops.index.in_chunk(pos) {
                if let Ok((item, _)) = drops.active.get(id) {
                    self.parked.entry(pos).or_default().push(*item);
                    commands.entity(id).despawn();
                }
            }
        }
    }

    /// Restores returning stacks and wakes existing stacks only where the arriving terrain can touch them.
    pub(super) fn stream(
        mut commands: Commands<'_, '_>,
        mut storage: ResMut<'_, Self>,
        added: Query<'_, '_, &ChunkCoord, Added<ChunkData>>,
        reader: VoxelReader<'_, '_>,
        mut drops: StreamDrops<'_, '_>,
    ) {
        let view = reader.view();
        storage.park(&view, &drops, &mut commands);
        let StreamDrops {
            scratch,
            index,
            active,
        } = &mut drops;
        let collider = VoxelCollider::new(&view);
        scratch.arrivals.clear();
        scratch.bins.clear();
        for coord in &added {
            if let Some(items) = storage.parked.remove(&coord.0) {
                for mut item in items {
                    // Neighboring tall shapes may have changed while the stack was parked.
                    if let Some(offset) = collider.separation(item.bounds()) {
                        item.wake(offset);
                    }
                    item.spawn(&mut commands);
                }
            }
            if !index.is_empty() {
                scratch.arrivals.insert(coord.0);
                scratch.bins.extend(index.near_chunk(coord.0));
            }
        }
        let StreamCandidates {
            arrivals,
            bins,
            items,
        } = &mut **scratch;
        items.clear();
        for bin in bins.drain() {
            items.extend(index.in_bin(bin));
        }
        for id in items.drain(..) {
            let Ok((mut item, transform)) = active.get_mut(id) else {
                continue;
            };
            if !storage.departures.is_empty()
                && storage.departures.contains(&item.chunk())
            {
                continue;
            }
            if item
                .contact_bounds()
                .collision_cells()
                .any(|cell| arrivals.contains(&ChunkPos::from_world(cell).0))
                && let Some(offset) = collider.separation(item.bounds())
            {
                item.wake(offset);
                index.track(id, item.position());
                // Position sync already ran this frame. Publish the new physical center now.
                if let Some(mut transform) = transform {
                    transform.translation = item.position();
                }
                commands.entity(id).remove::<MergeSlot>();
            }
        }
        storage.departures.clear();
    }

    /// Discards suspended stacks and queued departures at the end of their world session.
    pub(super) fn clear(mut storage: ResMut<'_, Self>) {
        *storage = Self::default();
    }
}
