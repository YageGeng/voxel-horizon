//! Session-local storage for stacks in unloaded chunks.
use std::collections::{HashMap, HashSet};

use bevy::prelude::*;
use voxel_chunk::ChunkPos;
use voxel_physics::VoxelCollider;

use super::DroppedItem;
use crate::{ChunkCoord, ChunkData, ChunkMap, ReadVoxels, VoxelReader};

#[derive(Resource, Default)]
pub(super) struct DormantDrops(HashMap<ChunkPos, Vec<DroppedItem>>);

impl DormantDrops {
    /// Freezes stacks whose owning chunks were unloaded in this streaming pass.
    pub(super) fn park(
        mut commands: Commands<'_, '_>,
        mut parked: ResMut<'_, Self>,
        chunks: Res<'_, ChunkMap>,
        loaded: Query<'_, '_, (), With<ChunkData>>,
        mut removed: RemovedComponents<'_, '_, ChunkData>,
        drops: Query<'_, '_, (Entity, &DroppedItem)>,
    ) {
        if removed.read().count() != 0 {
            for (entity, item) in &drops {
                let chunk =
                    ChunkPos::from_world(item.position().floor().as_ivec3()).0;
                if !chunks
                    .0
                    .get(&chunk)
                    .is_some_and(|&entity| loaded.contains(entity))
                {
                    parked.0.entry(chunk).or_default().push(*item);
                    commands.entity(entity).despawn();
                }
            }
        }
    }

    /// Moves each frozen stack back to the active world exactly once as its terrain returns.
    pub(super) fn resume(
        mut commands: Commands<'_, '_>,
        mut parked: ResMut<'_, Self>,
        added: Query<'_, '_, &ChunkCoord, Added<ChunkData>>,
        mut active: Query<'_, '_, (Entity, &mut DroppedItem)>,
        reader: VoxelReader<'_, '_>,
        mut arrivals: Local<'_, HashSet<ChunkPos>>,
    ) {
        arrivals.clear();
        let view = reader.view();
        let collider = VoxelCollider::new(&view);
        for coord in &added {
            arrivals.insert(coord.0);
            if let Some(items) = parked.0.remove(&coord.0) {
                for mut item in items {
                    // A fence in a neighboring chunk may have grown into this position while parked.
                    if let Some(offset) = collider.separation(item.bounds()) {
                        item.wake(offset);
                    }
                    item.spawn(&mut commands);
                }
            }
        }
        if arrivals.is_empty() {
            return;
        }
        for (id, mut item) in &mut active {
            // Missing chunks act as solid walls. A newly loaded neighbor may remove that
            // support or introduce a fence projecting above the owning chunk.
            if item
                .contact_bounds()
                .collision_cells()
                .any(|cell| arrivals.contains(&ChunkPos::from_world(cell).0))
                && let Some(offset) = collider.separation(item.bounds())
            {
                item.wake(offset);
                commands.entity(id).remove::<super::MergeSlot>();
            }
        }
    }

    /// Discards parked stacks at the end of their world session.
    pub(super) fn clear(mut parked: ResMut<'_, Self>) {
        parked.0.clear();
    }
}
