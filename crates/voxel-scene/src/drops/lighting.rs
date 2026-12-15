//! Publishes a sampled chunk light as a per-instance mesh tag.
use bevy::ecs::{change_detection::Tick, query::QueryData};
use bevy::{mesh::MeshTag, prelude::*};

use crate::lighting::LightReader;
use voxel_world::{ChunkMap, DroppedItem};

#[derive(Component, Default)]
pub(super) struct ItemLight(Option<((IVec3, Entity, Tick), u8)>);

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
    global: &'static GlobalTransform,
    sample: &'static mut ItemLight,
    tag: &'static mut MeshTag,
    visibility: &'static mut Visibility,
}

impl ItemLight {
    /// Requests each object's occupied field and updates its tag on cell or light changes.
    pub(super) fn sample(
        mut lights: LightReader<'_, '_>,
        chunks: Res<'_, ChunkMap>,
        holders: Query<'_, '_, &GlobalTransform>,
        mut objects: Query<'_, '_, LitObject>,
    ) {
        for mut object in &mut objects {
            // Transform propagation already ran, including for newly attached models.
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
            // Mirror the one-based GPU palette. Recheck when a stationary item's
            // column arrives late, without duplicating the shared item mesh.
            let row = chunks
                .0
                .biome(cell.x, cell.z)
                .map_or(0, |biome| biome as u8 + 1);
            if let Some(sample) = lights.sample(cell) {
                if object.sample.0 == Some((sample.stamp, row)) {
                    continue;
                }
                // The low byte stays the exact light sample. The next byte is display-only.
                let tag =
                    u32::from(u8::from(sample.levels)) | (u32::from(row) << 8);
                object.tag.set_if_neq(MeshTag::new(tag));
                object.visibility.set_if_neq(Visibility::Inherited);
                object.sample.0 = Some((sample.stamp, row));
            } else {
                // Keep the last available light but never carry the previous
                // column's tint while an adjacent chunk's light field rebuilds.
                // A new visible drop also gets its row before its first light sample.
                let tag = (object.tag.value & 255) | (u32::from(row) << 8);
                object.tag.set_if_neq(MeshTag::new(tag));
                if let Some((stamp, previous)) = object.sample.0
                    && previous != row
                {
                    object.sample.0 = Some((stamp, row));
                }
            }
        }
    }
}
