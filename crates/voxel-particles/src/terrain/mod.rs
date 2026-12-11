//! Shared, demand-loaded voxel pages for GPU-simulated fragments.
mod motion;
mod page;
mod region;

use std::collections::{HashMap, HashSet, VecDeque};

use super::burst::Burst;
use bevy::asset::RenderAssetUsages;
use bevy::math::I64Vec3;
use bevy::prelude::*;
use bevy::render::{
    ExtractSchedule, Render, RenderApp, RenderSystems,
    render_resource::{Extent3d, TextureDimension, TextureFormat},
};
use region::LightRegion;
use typed_builder::TypedBuilder;
use voxel_block::{Aabb, BlockId, BlockRegistry};
use voxel_state::GameState;
use voxel_world::LightDemand;

pub(super) use motion::TerrainMotion;
use page::{PageSource, TerrainPage, TerrainUploads};

/// One atlas bank is one immutable GPU binding. Each page fits the complete ballistic envelope of
/// a burst originating in a 16³ group, including the owning cells of tall fences.
const SIDE: u32 = 32;
const BANK_PAGES: u32 = 8;

/// Packed shape classes. A newly allocated (zeroed) page is solid until it has world data.
const FULL: u8 = 0;
const EMPTY: u8 = 2;
const SHAPED: u8 = 4;

/// Loads the collision and light environment only while visual effects are alive.
pub(super) struct ParticleTerrainPlugin;

impl Plugin for ParticleTerrainPlugin {
    /// Publishes dirty chunk intersections before the frame's GPU simulation runs.
    fn build(&self, app: &mut App) {
        app.init_resource::<ParticleTerrain>()
            .init_resource::<TerrainUploads>()
            .add_systems(
                PostUpdate,
                ParticleTerrain::refresh
                    .before(LightDemand::maintain)
                    .run_if(in_state(GameState::InGame)),
            )
            .add_systems(OnExit(GameState::InGame), ParticleTerrain::clear);
        if let Some(render) = app.get_sub_app_mut(RenderApp) {
            render
                .init_resource::<TerrainUploads>()
                .add_systems(ExtractSchedule, TerrainUploads::extract)
                .add_systems(
                    Render,
                    TerrainUploads::write
                        .in_set(RenderSystems::PrepareResources),
                );
        }
    }
}

/// Address of one shared voxel page in the world's GPU atlas set.
#[derive(Clone, TypedBuilder)]
struct PageLocation {
    origin: IVec3,
    page: u32,
    bank: usize,
    textures: [Handle<Image>; 2],
}

/// Keeps a page resident and requests light only within this emitter's flight envelope.
#[derive(Component, Clone)]
pub(super) struct TerrainBinding {
    location: PageLocation,
    light: LightRegion,
}

impl TerrainBinding {
    /// Returns the world cell at the minimum corner of this page.
    pub(super) fn origin(&self) -> IVec3 {
        self.location.origin
    }

    /// Returns the page's vertical slice index within the atlas.
    pub(super) fn page(&self) -> u32 {
        self.location.page
    }

    /// Indexes the bank within this world's atlas set, also selecting Hanabi's texture layout.
    pub(super) fn bank(&self) -> usize {
        self.location.bank
    }

    /// Provides material slots zero (live cells) and one (registered shapes).
    pub(super) fn textures(&self) -> [Handle<Image>; 2] {
        self.location.textures.clone()
    }
}

/// Resident pages, their bounded atlases and the current content pack's collision table.
#[derive(Resource, TypedBuilder)]
pub(super) struct ParticleTerrain {
    #[builder(default, setter(skip))]
    shapes: Option<CollisionTable>,
    #[builder(default, setter(skip))]
    pages: HashMap<IVec3, TerrainPage>,
    /// Pages no burst uses, oldest first. They keep their slot and upload stamps, so another
    /// burst in the same place re-encodes only the chunks that changed meanwhile; a slot is
    /// reclaimed only when a new page finds no free one.
    #[builder(default, setter(skip))]
    idle: VecDeque<TerrainPage>,
    #[builder(default, setter(skip))]
    banks: Vec<TerrainBank>,
}

/// Slots never used by any page yet; idle pages give theirs up on demand.
struct TerrainBank {
    image: Handle<Image>,
    free: Vec<u32>,
}

impl Default for ParticleTerrain {
    /// Starts with no pages, atlases or compiled collision shapes.
    fn default() -> Self {
        Self::builder().build()
    }
}

impl ParticleTerrain {
    /// Builds the pack's collision table ahead of the first burst.
    pub(super) fn prepare(
        &mut self,
        registry: &BlockRegistry,
        images: &mut Assets<Image>,
    ) {
        self.shapes
            .get_or_insert_with(|| CollisionTable::new(registry, images));
    }

    /// Gets a shared page covering this burst, growing storage only for disjoint live regions.
    pub(super) fn bind(
        &mut self,
        burst: &Burst,
        registry: &BlockRegistry,
        images: &mut Assets<Image>,
    ) -> TerrainBinding {
        let cell = burst.origin.floor().as_ivec3();
        // Keep all 32 cells representable, even on the two outermost horizontal chunks.
        let group = cell.as_i64vec3().div_euclid(I64Vec3::splat(16)) * 16;
        let origin = (group - I64Vec3::new(8, 14, 8))
            .clamp(
                I64Vec3::splat(i64::from(i32::MIN)),
                I64Vec3::splat(i64::from(i32::MAX) - i64::from(SIDE - 1)),
            )
            .as_ivec3();
        let light = LightRegion::new(burst, origin);
        if let Some(page) = self.pages.get(&origin) {
            return TerrainBinding {
                location: page.location.clone(),
                light,
            };
        }
        if let Some(index) = self
            .idle
            .iter()
            .position(|page| page.location.origin == origin)
            && let Some(page) = self.idle.remove(index)
        {
            let location = page.location.clone();
            self.pages.insert(origin, page);
            return TerrainBinding { location, light };
        }
        let shapes = self
            .shapes
            .get_or_insert_with(|| CollisionTable::new(registry, images));
        let free_slot = self
            .banks
            .iter_mut()
            .enumerate()
            .find_map(|(index, bank)| {
                bank.free
                    .pop()
                    .map(|page| (index, page, bank.image.clone()))
            })
            .or_else(|| {
                let oldest = self.idle.pop_front()?.location;
                Some((oldest.bank, oldest.page, oldest.textures[0].clone()))
            });
        let (bank, index, image) = free_slot.unwrap_or_else(|| {
            let image = Image::new_uninit(
                Extent3d {
                    width: SIDE,
                    height: SIDE * BANK_PAGES,
                    depth_or_array_layers: SIDE,
                },
                TextureDimension::D2,
                TextureFormat::Rgba8Unorm,
                RenderAssetUsages::RENDER_WORLD,
            );
            let bank = self.banks.len();
            let image = images.add(image);
            tracing::debug!("Allocating voxel particle terrain atlas {}", bank);
            self.banks.push(TerrainBank {
                image: image.clone(),
                free: (1..BANK_PAGES).rev().collect(),
            });
            (bank, 0, image)
        });
        let location = PageLocation::builder()
            .origin(origin)
            .page(index)
            .bank(bank)
            .textures([image, shapes.image.clone()])
            .build();
        self.pages
            .insert(origin, TerrainPage::new(location.clone()));
        TerrainBinding { location, light }
    }

    /// Idles pages no burst uses and only encodes pages whose contributing chunk stamps changed.
    fn refresh(
        mut terrain: ResMut<'_, Self>,
        bindings: Query<'_, '_, &TerrainBinding>,
        source: PageSource<'_, '_>,
        mut uploads: ResMut<'_, TerrainUploads>,
        mut active: Local<'_, HashSet<IVec3>>,
        mut lights: ResMut<'_, LightDemand>,
    ) {
        uploads.clear();
        active.clear();
        for binding in &bindings {
            active.insert(binding.location.origin);
            lights.extend(binding.light.chunks());
        }
        let Self {
            shapes,
            pages,
            idle,
            ..
        } = &mut *terrain;
        let Some(shapes) = shapes.as_ref() else {
            return;
        };
        idle.extend(
            pages
                .extract_if(|origin, _| !active.contains(origin))
                .map(|(_, page)| page),
        );
        for page in pages.values_mut() {
            page.refresh(&source, &shapes.classes, &mut uploads);
        }
    }

    /// Drops this world's images and addresses. All emitters leave with the game state; Hanabi
    /// invalidates the property bind groups on the last release, so fresh textures can safely
    /// reuse the same bank layout keys in the next world.
    fn clear(
        mut terrain: ResMut<'_, Self>,
        mut uploads: ResMut<'_, TerrainUploads>,
    ) {
        terrain.pages.clear();
        terrain.idle.clear();
        terrain.banks.clear();
        terrain.shapes = None;
        uploads.clear();
    }
}

/// Shape lookup: one absolute word offset per state, followed by count and six exact f32 words per box.
struct CollisionTable {
    image: Handle<Image>,
    classes: Vec<u8>,
}

impl CollisionTable {
    /// Keeps the common empty and full states in cell flags, reserving lookups for custom shapes.
    fn new(registry: &BlockRegistry, images: &mut Assets<Image>) -> Self {
        let state_count = registry.state_count();
        let mut offsets = vec![0; state_count];
        let mut geometry = Vec::new();
        let mut classes = Vec::with_capacity(state_count);
        for (id, offset) in offsets.iter_mut().enumerate() {
            let boxes = registry.state(BlockId(id as u16)).collision.as_slice();
            let class = match boxes {
                [] => EMPTY,
                [b] if *b == Aabb::FULL => FULL,
                _ => {
                    *offset = (state_count + geometry.len()) as u32;
                    geometry.push(boxes.len() as u32);
                    for b in boxes {
                        geometry.extend(
                            b.min
                                .to_array()
                                .into_iter()
                                .chain(b.max.to_array())
                                .map(f32::to_bits),
                        );
                    }
                    SHAPED
                },
            };
            classes.push(class);
        }
        let mut words = offsets;
        words.append(&mut geometry);
        let width = words.len().clamp(1, 1024);
        let height = words.len().div_ceil(width).max(1);
        words.resize(width * height, 0);
        // Store each word as four UNORM bytes: sampled floats are universally filterable in Hanabi.
        let data = words.into_iter().flat_map(u32::to_le_bytes).collect();
        let mut image = Image::new(
            Extent3d {
                width: width as u32,
                height: height as u32,
                depth_or_array_layers: 1,
            },
            TextureDimension::D2,
            data,
            TextureFormat::Rgba8Unorm,
            RenderAssetUsages::RENDER_WORLD,
        );
        image.sampler = bevy::image::ImageSampler::nearest();
        Self {
            image: images.add(image),
            classes,
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::MiningDebris;
    use bevy::ecs::system::RunSystemOnce;
    use voxel_block::RegistryBuilder;

    use super::*;

    /// A central flake needs one chunk. Bursts sharing its page can independently lease the next chunk.
    #[test]
    fn light_demand_tracks_the_emitter_instead_of_the_shared_page() {
        let registry = empty_registry();
        let mut images = Assets::<Image>::default();
        let mut terrain = ParticleTerrain::default();
        let chips = |x| MiningDebris::Chips {
            state: BlockId::AIR,
            point: Vec3::new(x, 16.5, 16.5),
            away: Vec3::X,
        };
        let central = terrain.bind(
            &Burst::new(chips(16.5), &registry),
            &registry,
            &mut images,
        );
        let edge = terrain.bind(
            &Burst::new(chips(31.95), &registry),
            &registry,
            &mut images,
        );
        assert_eq!(central.origin(), edge.origin());
        let mut world = World::new();
        world.init_resource::<voxel_world::ChunkMap>();
        world.init_resource::<LightDemand>();
        world.init_resource::<TerrainUploads>();
        world.init_resource::<Time>();
        world.insert_resource(terrain);
        let chunks = [IVec3::ZERO, IVec3::X, IVec3::Y].map(|pos| {
            let id = world.spawn_empty().id();
            world
                .resource_mut::<voxel_world::ChunkMap>()
                .0
                .insert(voxel_chunk::ChunkPos(pos), id);
            id
        });
        let update = |world: &mut World| {
            world
                .run_system_once(ParticleTerrain::refresh)
                .expect("terrain upload resources exist");
            world
                .run_system_once(LightDemand::maintain)
                .expect("light lease resources exist");
            chunks.map(|id| {
                world.get::<voxel_world::ChunkIllumination>(id).is_some()
            })
        };
        let at_center = world.spawn(central).id();
        assert_eq!(update(&mut world), [true, false, false]);
        let at_edge = world.spawn(edge).id();
        assert_eq!(update(&mut world), [true, true, false]);
        // Park the edge emitter, keeping the central emitter active in the very same atlas slot.
        world.entity_mut(at_edge).remove::<TerrainBinding>();
        world
            .resource_mut::<Time>()
            .advance_by(std::time::Duration::from_secs(6));
        assert_eq!(update(&mut world), [true, false, false]);
        assert!(world.get::<TerrainBinding>(at_center).is_some());
    }

    /// Both extreme integer block events retain their actual chunk and a fully representable 32-cell page.
    #[test]
    fn pages_and_light_do_not_wrap_at_the_horizontal_limits() {
        let registry = empty_registry();
        let mut images = Assets::<Image>::default();
        let mut terrain = ParticleTerrain::default();
        for (edge, minimum) in [(i32::MIN, i32::MIN), (i32::MAX, i32::MAX - 31)]
        {
            let cell = IVec3::new(edge, 16, edge);
            let binding = terrain.bind(
                &Burst::new(
                    MiningDebris::Break {
                        state: BlockId::AIR,
                        cell,
                    },
                    &registry,
                ),
                &registry,
                &mut images,
            );
            assert_eq!(binding.origin().xz(), IVec2::splat(minimum));
            assert_eq!(
                binding.light.chunks().collect::<Vec<_>>(),
                [voxel_chunk::ChunkPos::from_world(cell).0]
            );
        }
        let mut world = World::new();
        world.init_resource::<voxel_world::ChunkMap>();
        let mut state = bevy::ecs::system::SystemState::<
            PageSource<'static, 'static>,
        >::new(&mut world);
        for page in terrain.pages.values_mut() {
            page.refresh(
                &state.get(&world).expect("fixture source"),
                &[EMPTY],
                &mut TerrainUploads::default(),
            );
        }
    }

    /// Builds the air-only pack shared by page addressing tests.
    fn empty_registry() -> BlockRegistry {
        RegistryBuilder::builder()
            .data(&Default::default())
            .states(&Default::default())
            .tags(&Default::default())
            .models(&Default::default())
            .textures(&Default::default())
            .build()
            .build()
            .expect("empty pack contains air")
    }

    /// Reloading worlds replaces every texture while reusing the same two GPU layout keys.
    #[test]
    fn world_reentry_reuses_bank_layouts_with_new_images() {
        let registry = empty_registry();
        let mut world = World::new();
        world.init_resource::<ParticleTerrain>();
        world.init_resource::<TerrainUploads>();
        let mut images = Assets::<Image>::default();
        let mut previous = Vec::new();
        for _ in 0..10 {
            let mut terrain = world.resource_mut::<ParticleTerrain>();
            let current = (0..=BANK_PAGES)
                .map(|page| {
                    let point = Vec3::X * (page * SIDE) as f32;
                    let binding = terrain.bind(
                        &Burst::new(
                            MiningDebris::Break {
                                state: BlockId::AIR,
                                cell: point.as_ivec3(),
                            },
                            &registry,
                        ),
                        &registry,
                        &mut images,
                    );
                    assert_eq!(binding.bank(), (page / BANK_PAGES) as usize);
                    assert_eq!(binding.page(), page % BANK_PAGES);
                    binding.textures()
                })
                .collect::<Vec<_>>();
            for (old, new) in previous.iter().zip(&current) {
                let [old_cells, old_shapes] = old;
                let [new_cells, new_shapes] = new;
                assert_ne!(old_cells, new_cells);
                assert_ne!(old_shapes, new_shapes);
            }
            previous = current;
            world
                .run_system_once(ParticleTerrain::clear)
                .expect("terrain resources are present");
        }
    }
}
