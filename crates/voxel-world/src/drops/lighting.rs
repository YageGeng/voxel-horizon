//! Requests terrain light fields for occupied chunks and publishes samples as per-instance mesh tags.
use bevy::{ecs::change_detection::Tick, mesh::MeshTag, prelude::*};
use std::collections::HashSet;
use voxel_chunk::ChunkPos;
use voxel_mesh::CellLights;

use super::DroppedItem;
use crate::{ChunkMap, NeedsMesh};

/// A pending request or the field from the most recent accepted mesh generation.
#[derive(Component, Default, Debug)]
pub(crate) struct ChunkIllumination(pub Option<CellLights>);

#[derive(Component, Default)]
pub(super) struct ItemLight(Option<(IVec3, Entity, Tick)>);

impl ItemLight {
    /// Refreshes tags on cell crossings and remeshes; releases fields when the last object leaves.
    pub(super) fn sample(
        mut commands: Commands<'_, '_>,
        map: Res<'_, ChunkMap>,
        fields: Query<'_, '_, (Entity, Ref<'_, ChunkIllumination>)>,
        mut items: Query<'_, '_, (&DroppedItem, &mut Self, &mut MeshTag)>,
        mut occupied: Local<'_, HashSet<Entity>>,
    ) {
        occupied.clear();
        for (item, mut sample, mut tag) in &mut items {
            let cell = item.position().floor().as_ivec3();
            let (chunk, local) = ChunkPos::from_world(cell);
            let Some(&id) = map.0.get(&chunk) else {
                continue;
            };
            let first = occupied.insert(id);
            let Ok((_, field)) = fields.get(id) else {
                if first {
                    commands
                        .entity(id)
                        .insert((ChunkIllumination::default(), NeedsMesh));
                }
                continue;
            };
            let stamp = Some((cell, id, field.last_changed()));
            if sample.0 != stamp
                && let Some(lights) = &field.0
            {
                tag.set_if_neq(MeshTag::new(u32::from(u8::from(
                    lights.at(local),
                ))));
                sample.0 = stamp;
            }
        }
        for (id, _) in &fields {
            if !occupied.contains(&id) {
                commands.entity(id).remove::<ChunkIllumination>();
            }
        }
    }
}
