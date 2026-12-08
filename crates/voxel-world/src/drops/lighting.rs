//! Requests terrain light fields for occupied chunks and publishes samples as per-instance mesh tags.
use bevy::ecs::{change_detection::Tick, query::QueryData};
use bevy::{mesh::MeshTag, prelude::*};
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

/// Lights an item from another entity's cell instead of its own: a held item takes its
/// holder's light, so reaching into a wall or a just-placed block never blacks it out.
#[derive(Clone, Copy, Component, Debug, Eq, PartialEq)]
#[require(ItemLight, MeshTag)]
pub struct LightFrom(pub Entity);

/// An object lit from the cell it occupies: a drop, a debris chip or a held item.
#[derive(QueryData)]
#[query_data(mutable)]
pub(super) struct LitObject {
    /// Drops light from their physics center instead of their render transform.
    drop: Option<&'static DroppedItem>,
    /// Held items light from their holder.
    holder: Option<&'static LightFrom>,
    global: Ref<'static, GlobalTransform>,
    sample: &'static mut ItemLight,
    tag: &'static mut MeshTag,
    visibility: &'static mut Visibility,
}

impl ItemLight {
    /// How long a chunk keeps its field after its last object leaves, so repeated strikes and
    /// quick pickups reuse it instead of remeshing the chunk each time.
    const LINGER: Duration = Duration::from_secs(5);

    /// Refreshes tags on cell crossings and remeshes; releases fields once a chunk stays empty.
    /// Serves dropped items, mining debris and held items; an object is shown once it has a
    /// light sample.
    #[expect(
        clippy::too_many_arguments,
        reason = "one read-only view per light source and the sampled objects"
    )]
    pub(super) fn sample(
        mut commands: Commands<'_, '_>,
        time: Res<'_, Time>,
        map: Res<'_, ChunkMap>,
        fields: Query<'_, '_, (Entity, Ref<'_, ChunkIllumination>)>,
        holders: Query<'_, '_, &GlobalTransform>,
        mut objects: Query<'_, '_, LitObject>,
        mut occupied: Local<'_, HashMap<Entity, Duration>>,
    ) {
        let now = time.elapsed();
        for mut object in &mut objects {
            // A new object's world transform is only valid once propagation has run.
            if object.drop.is_none() && object.global.is_added() {
                continue;
            }
            // Drops sample their physics center, not the bobbing render position; held items
            // their holder's position; other objects where they are in the world.
            let position = match (object.drop, object.holder) {
                (Some(drop), _) => drop.position(),
                (None, Some(&LightFrom(holder))) => {
                    let Ok(holder) = holders.get(holder) else {
                        continue;
                    };
                    holder.translation()
                }
                (None, None) => object.global.translation(),
            };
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
            if object.sample.0 != stamp
                && let Some(lights) = &field.0
            {
                object.tag.set_if_neq(MeshTag::new(u32::from(u8::from(
                    lights.at(local),
                ))));
                object.visibility.set_if_neq(Visibility::Inherited);
                object.sample.0 = stamp;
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
