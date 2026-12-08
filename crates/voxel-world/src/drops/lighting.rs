//! Publishes a sampled chunk light as a per-instance mesh tag.
use bevy::ecs::{change_detection::Tick, query::QueryData};
use bevy::{mesh::MeshTag, prelude::*};
use voxel_chunk::ChunkPos;

use super::DroppedItem;
use crate::ChunkMap;
use crate::lighting::{ChunkIllumination, LightDemand};

#[derive(Component, Default)]
pub(super) struct ItemLight(Option<(IVec3, Entity, Tick)>);

/// Lights an item from another entity's cell instead of its own: a held item takes its
/// holder's light, so reaching into a wall or a just-placed block never blacks it out.
#[derive(Clone, Copy, Component, Debug, Eq, PartialEq)]
#[require(ItemLight, MeshTag)]
pub struct LightFrom(pub Entity);

/// An object lit from the cell it occupies: a drop or a held item.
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
    /// Requests each object's occupied field and updates its tag on cell or light changes.
    pub(super) fn sample(
        map: Res<'_, ChunkMap>,
        fields: Query<'_, '_, Ref<'_, ChunkIllumination>>,
        mut demand: ResMut<'_, LightDemand>,
        holders: Query<'_, '_, &GlobalTransform>,
        mut objects: Query<'_, '_, LitObject>,
    ) {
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
            demand.extend([chunk]);
            let Ok(field) = fields.get(id) else {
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
    }
}
