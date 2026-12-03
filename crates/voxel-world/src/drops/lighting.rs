//! Requests terrain light fields for occupied chunks and publishes samples as per-instance mesh tags.
use bevy::{ecs::change_detection::Tick, mesh::MeshTag, prelude::*};
use std::collections::HashMap;
use std::time::Duration;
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
    /// How long a chunk keeps its field after its last object leaves, so repeated strikes and
    /// quick pickups reuse it instead of remeshing the chunk each time.
    const LINGER: Duration = Duration::from_secs(5);

    /// Refreshes tags on cell crossings and remeshes; releases fields once a chunk stays empty.
    /// Serves dropped items and mining debris; an object is shown once it has a light sample.
    pub(super) fn sample(
        mut commands: Commands<'_, '_>,
        time: Res<'_, Time>,
        map: Res<'_, ChunkMap>,
        fields: Query<'_, '_, (Entity, Ref<'_, ChunkIllumination>)>,
        mut items: Query<
            '_,
            '_,
            (
                Option<&DroppedItem>,
                &Transform,
                &mut Self,
                &mut MeshTag,
                &mut Visibility,
            ),
        >,
        mut occupied: Local<'_, HashMap<Entity, Duration>>,
    ) {
        let now = time.elapsed();
        for (item, transform, mut sample, mut tag, mut visibility) in &mut items
        {
            // Drops sample their physics center, not the bobbing render position.
            let position =
                item.map_or(transform.translation, DroppedItem::position);
            let cell = position.floor().as_ivec3();
            let (chunk, local) = ChunkPos::from_world(cell);
            let Some(&id) = map.0.get(&chunk) else {
                continue;
            };
            // Only the first object seen in a chunk this frame requests its field.
            let first = occupied.insert(id, now) != Some(now);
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
                visibility.set_if_neq(Visibility::Inherited);
                sample.0 = stamp;
            }
        }
        // Expiry also forgets chunks that unloaded while occupied.
        occupied.retain(|_, seen| now.saturating_sub(*seen) <= Self::LINGER);
        for (id, _) in &fields {
            if !occupied.contains_key(&id) {
                commands.entity(id).remove::<ChunkIllumination>();
            }
        }
    }
}
