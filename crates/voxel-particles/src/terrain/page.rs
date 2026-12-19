//! Publishes only changed chunk intersections to their existing volume in the GPU atlas.
use std::{collections::HashMap, sync::Arc};

use bevy::{
    ecs::{change_detection::Tick, system::SystemParam},
    prelude::*,
    render::{
        Extract,
        render_asset::RenderAssets,
        render_resource::{Extent3d, Origin3d, TexelCopyBufferLayout},
        renderer::RenderQueue,
        texture::GpuImage,
    },
};
use typed_builder::TypedBuilder;
use voxel_chunk::{Chunk, ChunkPos, LocalPos};
use voxel_mesh::CellLights;

use super::{EMPTY, FULL, PageLocation, ParticleTerrain, SIDE};
use voxel_scene::ChunkIllumination;
use voxel_world::{ChunkData, ChunkMap};

/// The entity and component ticks distinguish loads, unloads, edits and delayed lighting.
type ChunkStamp = Option<(Entity, Tick, Option<Tick>)>;

/// All source components are fetched once per contributing chunk.
#[derive(SystemParam)]
pub(super) struct PageSource<'w, 's> {
    map: Res<'w, ChunkMap>,
    chunks: Query<
        'w,
        's,
        (
            Ref<'static, ChunkData>,
            Option<Ref<'static, ChunkIllumination>>,
        ),
    >,
}

/// At most eight disjoint source rectangles cover one page. A fresh slot must overwrite all of them.
pub(super) struct TerrainPage {
    pub(super) location: PageLocation,
    stamps: Option<[ChunkStamp; 8]>,
}

impl TerrainPage {
    /// Records no stamps until this slot's previous contents have been overwritten.
    pub(super) fn new(location: PageLocation) -> Self {
        Self {
            location,
            stamps: None,
        }
    }

    /// Encodes each changed chunk's intersection with the page and leaves all other regions untouched.
    pub(super) fn refresh(
        &mut self,
        source: &PageSource<'_, '_>,
        classes: &[u8],
        uploads: &mut TerrainUploads,
    ) {
        let origin = self.location.origin;
        let (base, first) = ChunkPos::from_world(origin);
        let initial = self.stamps.is_none();
        let stamps = self.stamps.get_or_insert([None; 8]);
        for (i, saved) in stamps.iter_mut().enumerate() {
            let offset = IVec3::new(
                (i & 1) as i32,
                (i >> 2) as i32,
                ((i >> 1) & 1) as i32,
            );
            // Use offsets from the page, so a neighbour beyond i32::MAX never needs a world origin.
            let delta = offset * Chunk::SIZE - first.as_ivec3();
            let lo = delta.max(IVec3::ZERO);
            let hi = (delta + IVec3::splat(Chunk::SIZE))
                .min(IVec3::splat(SIDE as i32));
            if lo.cmpge(hi).any() {
                continue;
            }
            let pos = ChunkPos(base.0 + offset);
            let resident = source.map.0.get(&pos).and_then(|&id| {
                let (data, light) = source.chunks.get(id).ok()?;
                // The pending lease has no light bytes to upload until meshing completes.
                Some((id, data, light.filter(|field| field.0.is_some())))
            });
            let stamp = resident.as_ref().map(|(id, data, light)| {
                (
                    *id,
                    data.last_changed(),
                    light.as_ref().map(|l| l.last_changed()),
                )
            });
            if !initial && *saved == stamp {
                continue;
            }
            *saved = stamp;
            let data = resident.as_ref().map(|(_, data, _)| data.0.as_ref());
            let light = resident
                .as_ref()
                .and_then(|(_, _, light)| light.as_ref()?.0.as_ref());
            let size = (hi - lo).as_uvec3();
            let pixels = PagePatch::encode(
                (lo - delta).as_uvec3(),
                size,
                pos,
                data,
                light,
                classes,
            );
            let patch = PagePatch::builder()
                .atlas((self.location.textures[0].id(), self.location.page))
                .offset(lo.as_uvec3())
                .size(size)
                .pixels(pixels)
                .build();
            uploads.0.insert((origin, i), Arc::new(patch));
        }
    }
}

/// A packed patch in X, then Z, then Y order. One GPU write covers the entire intersection.
#[derive(TypedBuilder)]
struct PagePatch {
    atlas: (AssetId<Image>, u32),
    offset: UVec3,
    size: UVec3,
    pixels: Vec<u8>,
}

impl PagePatch {
    /// Packs collision classes and current light; unloaded chunks are solid and out-of-world cells are air.
    fn encode(
        local: UVec3,
        size: UVec3,
        pos: ChunkPos,
        data: Option<&Chunk>,
        light: Option<&CellLights>,
        classes: &[u8],
    ) -> Vec<u8> {
        let count = size.element_product() as usize;
        let Some(data) = data else {
            return [0, 0, 0, if pos.in_world() { FULL } else { EMPTY }]
                .repeat(count);
        };
        let pack = |id: voxel_block::BlockId, sample: Option<u8>| {
            let [low, high] = id.0.to_le_bytes();
            let class =
                classes.get(usize::from(id.0)).copied().unwrap_or(EMPTY);
            [
                low,
                high,
                sample.unwrap_or_default(),
                class | u8::from(sample.is_some()),
            ]
        };
        if let Chunk::Uniform(id) = data {
            match light {
                None => return pack(*id, None).repeat(count),
                Some(CellLights::Uniform(level)) => {
                    return pack(*id, Some(u8::from(*level))).repeat(count);
                },
                _ => (),
            }
        }
        let end = local + size;
        let mut bytes = Vec::with_capacity(count * 4);
        for y in local.y..end.y {
            for z in local.z..end.z {
                for x in local.x..end.x {
                    let cell = LocalPos::new(x, y, z)
                        .expect("intersection lies inside the source chunk");
                    bytes.extend_from_slice(&pack(
                        data.get(cell),
                        light.map(|f| u8::from(f.at(cell))),
                    ));
                }
            }
        }
        bytes
    }
}

/// Last pending patch per page and source chunk, shared across the render extraction boundary.
#[derive(Resource, Default)]
pub(super) struct TerrainUploads(HashMap<(IVec3, usize), Arc<PagePatch>>);

impl TerrainUploads {
    /// Drops the previous frame's records; extraction retains pending writes independently.
    pub(super) fn clear(&mut self) {
        self.0.clear();
    }

    /// A new patch supersedes the same intersection; recycling a slot invalidates all its old patches.
    pub(super) fn extract(
        source: Extract<'_, '_, Res<'static, Self>>,
        terrain: Extract<'_, '_, Res<'static, ParticleTerrain>>,
        mut pending: ResMut<'_, Self>,
    ) {
        pending.0.retain(|(origin, _), patch| {
            terrain.pages.get(origin).is_some_and(|p| {
                patch.atlas == (p.location.textures[0].id(), p.location.page)
            })
        });
        pending.0.extend(
            source
                .0
                .iter()
                .map(|(&key, patch)| (key, Arc::clone(patch))),
        );
    }

    /// A tightly packed rectangular upload preserves the texture and all other chunk slices.
    pub(super) fn write(
        images: Res<'_, RenderAssets<GpuImage>>,
        queue: Res<'_, RenderQueue>,
        mut pending: ResMut<'_, Self>,
    ) {
        pending.0.retain(|_, patch| {
            let (id, page) = patch.atlas;
            let Some(image) = images.get(id) else {
                return true;
            };
            let mut target = image.texture.as_image_copy();
            target.origin = Origin3d {
                x: patch.offset.x,
                y: page * SIDE + patch.offset.z,
                z: patch.offset.y,
            };
            queue.write_texture(
                target,
                &patch.pixels,
                TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(patch.size.x * 4),
                    rows_per_image: Some(patch.size.z),
                },
                Extent3d {
                    width: patch.size.x,
                    height: patch.size.z,
                    depth_or_array_layers: patch.size.y,
                },
            );
            false
        });
    }
}

#[cfg(test)]
mod tests {
    use bevy::ecs::system::SystemState;
    use voxel_block::BlockId;
    use voxel_mesh::LightLevels;

    use super::*;

    /// A negative-coordinate chunk edit uploads its exact intersection. Loading, relighting and unloading do likewise.
    #[test]
    fn uploads_only_the_changed_intersection() {
        let mut world = World::new();
        world.init_resource::<ChunkMap>();
        // Negative horizontally, but on the world's lowest row: chunks below it are out of the
        // world and read as empty instead of as unloaded solid.
        let pos = ChunkPos(IVec3::new(-1, 0, -1));
        let block = world
            .spawn(ChunkData(Arc::new(Chunk::Uniform(BlockId(1)))))
            .id();
        world.resource_mut::<ChunkMap>().0.insert(pos, block);
        let mut state =
            SystemState::<PageSource<'static, 'static>>::new(&mut world);
        let origin = IVec3::new(-8, 18, -8);
        let mut page = TerrainPage::new(
            PageLocation::builder()
                .origin(origin)
                .page(2)
                .bank(0)
                .textures(Default::default())
                .build(),
        );
        let refresh =
            |world: &World,
             state: &mut SystemState<PageSource<'static, 'static>>,
             page: &mut TerrainPage| {
                let mut uploads = TerrainUploads::default();
                page.refresh(
                    &state.get(world).expect("supplied resources"),
                    &[EMPTY, FULL],
                    &mut uploads,
                );
                uploads
            };
        let first = refresh(&world, &mut state, &mut page);
        assert_eq!(first.0.len(), 8);
        assert_eq!(
            first.0.values().map(|p| p.pixels.len()).sum::<usize>(),
            128 * 1024
        );
        assert_eq!(first.0[&(origin, 0)].pixels[..4], [1, 0, 0, FULL]);
        assert!(refresh(&world, &mut state, &mut page).0.is_empty());
        // Requesting a field changes no GPU bytes until a mesh job supplies actual samples.
        world.increment_change_tick();
        world.entity_mut(block).insert(ChunkIllumination::default());
        assert!(refresh(&world, &mut state, &mut page).0.is_empty());
        world.increment_change_tick();
        world.entity_mut(block).insert(ChunkIllumination(Some(
            CellLights::Uniform(LightLevels::new(2, 11)),
        )));
        let check = |world: &World,
                     state: &mut SystemState<PageSource<'static, 'static>>,
                     page: &mut TerrainPage,
                     pixel: [u8; 4]| {
            let uploads = refresh(world, state, page);
            assert_eq!(uploads.0.len(), 1);
            let patch = &uploads.0[&(origin, 0)];
            assert_eq!(patch.offset, UVec3::ZERO);
            assert_eq!(patch.size, UVec3::new(8, 14, 8));
            assert_eq!(patch.pixels, pixel.repeat(8 * 14 * 8));
        };
        check(&world, &mut state, &mut page, [1, 0, 0xdb, FULL | 1]);
        world.increment_change_tick();
        world
            .entity_mut(block)
            .insert(ChunkData(Arc::new(Chunk::Uniform(BlockId::AIR))));
        check(&world, &mut state, &mut page, [0, 0, 0xdb, EMPTY | 1]);
        world.resource_mut::<ChunkMap>().0.remove(&pos);
        check(&world, &mut state, &mut page, [0, 0, 0, FULL]);
    }
}
