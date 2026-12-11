//! Publishes a sampled chunk light as a per-instance mesh tag.
use bevy::ecs::{change_detection::Tick, query::QueryData};
use bevy::{mesh::MeshTag, prelude::*};

use crate::lighting::LightReader;
use voxel_world::DroppedItem;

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
        mut lights: LightReader<'_, '_>,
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
                },
                (None, None) => object.global.translation(),
            };
            let cell = position.floor().as_ivec3();
            if let Some(sample) = lights.sample(cell)
                && object.sample.0 != Some(sample.stamp)
            {
                object.tag.set_if_neq(MeshTag::new(u32::from(u8::from(
                    sample.levels,
                ))));
                object.visibility.set_if_neq(Visibility::Inherited);
                object.sample.0 = Some(sample.stamp);
            }
        }
    }
}
