//! Extend the view beyond the authoritative voxel ring without asking the server
//! for any new chunks. The fog follows the nearest unfinished tile, in every direction.
// Player silhouettes have a different lifetime from natural terrain.
mod landmarks;
mod mesh;
mod transition;

use crate::{eye::RenderAnchor, fog};
use bevy::{
    asset::RenderAssetUsages,
    ecs::system::SystemParam,
    image::ImageSampler,
    light::NotShadowCaster,
    mesh::MeshTag,
    prelude::*,
    render::{
        render_resource::{
            AsBindGroup, Extent3d, TextureDimension, TextureFormat,
        },
        storage::ShaderBuffer,
    },
    shader::ShaderRef,
    tasks::{AsyncComputeTaskPool, Task, futures::check_ready},
};
use std::{collections::HashMap, sync::Arc, time::Duration};
use typed_builder::TypedBuilder;
use voxel_assets::Blocks;
use voxel_core::GameState;
use voxel_render::{
    FogBuffer, HeightMap, HeightPatch, ImageLayer, ShaderOptions, SkyLight,
    WeatherMap,
};
use voxel_world::{
    DistantResolution, DistantTile, Generator, StreamingConfig, TaskOutcome,
};

pub(super) struct HorizonPlugin;

impl Plugin for HorizonPlugin {
    /// Only rendering clients have the shared sky and fog buffers.
    fn build(&self, app: &mut App) {
        if app.get_sub_app(bevy::render::RenderApp).is_none() {
            return;
        }
        app.add_plugins(MaterialPlugin::<HorizonMaterial>::default())
            .init_resource::<HorizonCoverage>()
            .init_resource::<Horizon>()
            .init_resource::<landmarks::LandmarkView>()
            .add_systems(
                OnExit(GameState::InGame),
                (Horizon::clear, landmarks::LandmarkView::clear),
            )
            .add_systems(
                Update,
                transition::EdgeLayers::update
                    .after(Horizon::stream)
                    .after(voxel_world::StreamingSet::Apply)
                    .run_if(in_state(GameState::InGame))
                    .run_if(resource_exists::<voxel_render::VoxelMaterials>),
            )
            .add_systems(
                Update,
                landmarks::LandmarkView::sync
                    .after(Horizon::stream)
                    .after(voxel_world::StreamingSet::Apply)
                    .run_if(in_state(GameState::InGame))
                    .run_if(resource_exists::<Generator>)
                    // Standalone renderers can enter the world before selecting a
                    // profile. Landmarks need the same view distance as the terrain.
                    .run_if(resource_exists::<ShaderOptions>),
            )
            .add_systems(
                Update,
                Horizon::stream
                    .before(fog::publish_fog)
                    .run_if(in_state(GameState::InGame))
                    .run_if(resource_exists::<Generator>)
                    .run_if(resource_exists::<HeightMap>)
                    .run_if(resource_exists::<FogBuffer>)
                    .run_if(resource_exists::<SkyLight>)
                    .run_if(resource_exists::<ShaderOptions>),
            );
    }
}

/// The render distance is published only after the interior has filled in.
#[derive(Resource, Default, Debug, Copy, Clone, PartialEq)]
pub struct HorizonCoverage {
    pub distance: f32,
    pub pending: usize,
}

impl HorizonCoverage {
    /// Retreat immediately on a teleport; reveal new landscape gradually.
    fn approach(self, limit: f32, pending: usize, delta: f32) -> Self {
        Self {
            distance: limit.min(self.distance + delta * 960.),
            pending,
        }
    }
}

#[derive(Asset, AsBindGroup, Debug, TypePath, Clone, TypedBuilder)]
struct HorizonMaterial {
    // The second vector carries the shared tile size, grid pitches and detail fade.
    #[uniform(100)]
    overlap: Vec4,
    #[uniform(100)]
    grid: Vec4,
    #[storage(107, read_only)]
    fog: Handle<ShaderBuffer>,
    #[storage(111, read_only)]
    sky: Handle<ShaderBuffer>,
    #[texture(118)]
    #[sampler(119)]
    heights: Handle<Image>,
    // Both arrays have independently clamped layers. Every tile and building
    // uses this one material, even when the camera crosses the detail boundary.
    #[texture(126, dimension = "2d_array")]
    #[sampler(127)]
    coarse: Handle<Image>,
    #[texture(131, dimension = "2d_array")]
    fine: Handle<Image>,
    #[texture(128)]
    strata: Handle<Image>,
    // Reuse the existing one-texel mip for otherwise untinted building blocks.
    #[texture(129, dimension = "2d_array")]
    #[builder(default)]
    block_array: Option<Handle<Image>>,
    /// Share the near terrain's weather bindings without rebuilding distant meshes.
    #[texture(121, dimension = "3d")]
    #[sampler(122)]
    weather: Handle<Image>,
    #[storage(123, read_only)]
    weather_window: Handle<ShaderBuffer>,
    #[texture(124)]
    #[sampler(125)]
    cloud_noise: Handle<Image>,
    #[texture(130)]
    rain: Handle<Image>,
}

impl Material for HorizonMaterial {
    /// Lower the front edge under the full-resolution terrain.
    fn vertex_shader() -> ShaderRef {
        "shaders/horizon.wesl".into()
    }

    /// Use the same atmosphere and cloud projection as near surfaces.
    fn fragment_shader() -> ShaderRef {
        "shaders/horizon.wesl".into()
    }

    /// Depth-only draws would not have the near clipping and terrain overlap.
    fn enable_prepass() -> bool {
        false
    }

    /// The horizon never casts a coarse shadow into a detailed chunk.
    fn enable_shadows() -> bool {
        false
    }
}

/// All uploads from one sampling pass must be published together.
struct BuiltTile {
    mesh: Mesh,
    patch: HeightPatch,
    surface: Vec<u8>,
}

#[derive(Clone, Copy)]
struct Resident {
    entity: Entity,
    resolution: DistantResolution,
    /// Global array slot retained until the replacement is actually published.
    slot: usize,
}

enum Tile {
    Pending {
        job: Task<TaskOutcome<Option<BuiltTile>>>,
        failures: u8,
        previous: Option<Resident>,
        resolution: DistantResolution,
        slot: usize,
    },
    Resident(Resident),
    Retry {
        after: Duration,
        previous: Option<Resident>,
        failures: u8,
    },
    /// The tile origin cannot be represented by the terrain generator.
    Unavailable,
}

impl Tile {
    /// A refinement job and its retries keep displaying the previous mesh.
    fn resident(&self) -> Option<Resident> {
        match self {
            Self::Resident(current) => Some(*current),
            Self::Pending { previous, .. } | Self::Retry { previous, .. } => {
                *previous
            },
            Self::Unavailable => None,
        }
    }
}

#[derive(Resource, Default)]
struct Horizon {
    tiles: HashMap<IVec2, Tile>,
    material: Option<Handle<HorizonMaterial>>,
    // Only a fully settled view can skip polling. The fog may still be advancing.
    settled: Option<(Window, f32)>,
}

#[derive(SystemParam, TypedBuilder)]
struct View<'w, 's> {
    anchor: RenderAnchor<'w, 's>,
    settings: Res<'w, ShaderOptions>,
    config: Res<'w, StreamingConfig>,
    time: Res<'w, Time>,
    sky: Res<'w, SkyLight>,
    weather: Res<'w, WeatherMap>,
    fog: Res<'w, FogBuffer>,
    materials: ResMut<'w, Assets<HorizonMaterial>>,
    meshes: ResMut<'w, Assets<Mesh>>,
    images: ResMut<'w, Assets<Image>>,
    uploads: MessageWriter<'w, ImageLayer>,
    heights: ResMut<'w, HeightMap>,
    generator: Res<'w, Generator>,
    blocks: Res<'w, Blocks>,
    #[builder(default)]
    textures: Option<Res<'w, voxel_assets::BlockTextures>>,
}

/// Two concentric radii avoid churning the farthest tiles as the eye moves.
#[derive(Clone, Copy, PartialEq)]
struct Window {
    eye: Vec2,
    reach: f32,
}

impl Window {
    const EDGE: f32 = DistantTile::SIZE as f32;
    const APRON: f32 = 48.;
    const DETAIL_START: f32 = 480.;
    const DETAIL_END: f32 = 704.;
    const REFINE_AHEAD: f32 = 64.;
    const KEEP_FINE: f32 = 192.;
    // Even the full Ultra apron fits the portable 256-layer limit. The fine
    // retention circle needs at most 56 slots, leaving room for worker overlap.
    const COARSE_LAYERS: usize = 256;
    const FINE_LAYERS: usize = 64;
    const SLOTS: usize = Self::COARSE_LAYERS + Self::FINE_LAYERS;

    /// Mesh tags address coarse layers first and fine layers immediately after them.
    fn slots(resolution: DistantResolution) -> std::ops::Range<usize> {
        match resolution {
            DistantResolution::Coarse => 0..Self::COARSE_LAYERS,
            DistantResolution::Fine => Self::COARSE_LAYERS..Self::SLOTS,
        }
    }

    /// Request refinement before the morph begins. Retain it across small
    /// reversals so motion near a boundary neither churns jobs nor pops tiles.
    fn resolution(
        distance: f32,
        current: Option<Resident>,
    ) -> DistantResolution {
        let keep =
            current.is_some_and(|r| r.resolution == DistantResolution::Fine);
        let threshold = Self::DETAIL_END
            + if keep {
                Self::KEEP_FINE
            } else {
                Self::REFINE_AHEAD
            };
        if distance <= threshold {
            DistantResolution::Fine
        } else {
            DistantResolution::Coarse
        }
    }

    /// Distance to the nearest point on a tile. Center distance misses corners.
    fn distance(&self, key: IVec2) -> f32 {
        let low = key.as_vec2() * Self::EDGE;
        self.eye.distance(self.eye.clamp(low, low + Self::EDGE))
    }

    /// Visit every tile intersecting the requested circle, including the
    /// owner across the origin if a negative eye looks into a positive tile.
    fn candidates(&self) -> impl Iterator<Item = (IVec2, f32)> + '_ {
        let limit = self.reach + Self::APRON;
        let low = ((self.eye - limit) / Self::EDGE).floor().as_ivec2();
        let high = ((self.eye + limit) / Self::EDGE).floor().as_ivec2();
        (low.y..=high.y).flat_map(move |z| {
            (low.x..=high.x).filter_map(move |x| {
                let key = IVec2::new(x, z);
                let distance = self.distance(key);
                (distance <= limit).then_some((key, distance))
            })
        })
    }
}

impl Horizon {
    /// Cancel pending jobs as well as despawning the resident tile entities.
    fn clear(
        mut horizon: ResMut<'_, Self>,
        mut coverage: ResMut<'_, HorizonCoverage>,
    ) {
        // Resident entities have DespawnOnExit. Dropping the handles here also
        // releases the old world's buffers when the render world catches up.
        *horizon = Self::default();
        *coverage = HorizonCoverage::default();
    }

    /// Allocate one independently filterable layer per resident or in-flight tile.
    fn surface_array(
        images: &mut Assets<Image>,
        resolution: DistantResolution,
    ) -> Handle<Image> {
        let side = resolution.side() as u32;
        let mut image = Image::new_fill(
            Extent3d {
                width: side,
                height: side,
                depth_or_array_layers: Window::slots(resolution).len() as u32,
            },
            TextureDimension::D2,
            &[0; 4],
            TextureFormat::Rgba8UnormSrgb,
            RenderAssetUsages::all(),
        );
        image.sampler = ImageSampler::linear();
        images.add(image)
    }

    /// Configuration changes touch a single material. Incremental tile uploads
    /// preserve its bind group and do not invalidate unrelated surfaces.
    fn material(&mut self, view: &mut View<'_, '_>) -> Handle<HorizonMaterial> {
        let end = fog::mesh_distance(&view.config);
        let overlap = Vec4::new(
            (end - 48.).max(8.),
            end,
            view.config.radius as f32,
            Window::DETAIL_END,
        );
        if let Some(handle) = &self.material {
            if view.config.is_changed()
                && let Some(mut material) = view.materials.get_mut(handle)
            {
                material.overlap = overlap;
            }
            return handle.clone();
        }
        tracing::info!(
            "streaming distant terrain for seed {} to {} blocks",
            view.generator.config().seed,
            view.settings.atmosphere.horizon.blocks()
        );
        let strata = view.images.add(
            mesh::Painter {
                generator: &view.generator,
                blocks: &view.blocks.0,
            }
            .strata(),
        );
        let handle = view.materials.add(
            HorizonMaterial::builder()
                .overlap(overlap)
                .grid(Vec4::new(
                    Window::EDGE,
                    DistantResolution::Coarse.step() as f32,
                    DistantResolution::Fine.step() as f32,
                    Window::DETAIL_START,
                ))
                .fog(view.fog.0.clone())
                .sky(view.sky.0.clone())
                .weather(view.weather.image.clone())
                .weather_window(view.weather.params.clone())
                .cloud_noise(view.weather.noise.clone())
                .rain(view.weather.rain.clone())
                .heights(view.heights.image.clone())
                .coarse(Self::surface_array(
                    &mut view.images,
                    DistantResolution::Coarse,
                ))
                .fine(Self::surface_array(
                    &mut view.images,
                    DistantResolution::Fine,
                ))
                .strata(strata)
                .block_array(
                    view.textures
                        .as_ref()
                        .map(|textures| textures.array.clone()),
                )
                .build(),
        );
        self.material = Some(handle.clone());
        handle
    }

    /// Finish only the tiles still in range, then give the next worker slots
    /// to the closest holes. Never block a simulation or network tick on this work.
    fn stream(
        mut commands: Commands<'_, '_>,
        mut horizon: ResMut<'_, Self>,
        mut coverage: ResMut<'_, HorizonCoverage>,
        mut view: View<'_, '_>,
    ) {
        let reach = view.settings.atmosphere.horizon.blocks() as f32;
        let eye = view.anchor.eye().map(|eye| eye.xz());
        let enabled = eye.is_some() && reach > fog::mesh_distance(&view.config);
        let window = Window {
            eye: eye.unwrap_or_default(),
            reach,
        };
        let changed = view.generator.is_changed() || view.blocks.is_changed();
        // Discard extracted references without announcing a fresh texture upload.
        view.heights.bypass_change_detection().begin_frame();
        if enabled
            && !changed
            && !view.config.is_changed()
            && let Some((last, limit)) = horizon.settled
            && window == last
        {
            let next = coverage.approach(limit, 0, view.time.delta_secs());
            coverage.set_if_neq(next);
            return;
        }
        horizon.settled = None;
        // Very rapid travel can leave obsolete layers in the unload apron.
        // Under pressure release only tiles outside the complete requested window.
        let crowded = horizon.tiles.len() >= Window::COARSE_LAYERS
            || horizon
                .tiles
                .values()
                .filter_map(Tile::resident)
                .filter(|r| r.resolution == DistantResolution::Fine)
                .count()
                >= Window::FINE_LAYERS;
        let keep = reach + if crowded { Window::APRON } else { Window::EDGE };
        horizon.tiles.retain(|&key, tile| {
            if enabled && !changed && window.distance(key) <= keep {
                return true;
            }
            if let Some(resident) = tile.resident() {
                commands.entity(resident.entity).try_despawn();
                view.heights.replace(&mut view.images, key, None);
            }
            false
        });
        if changed || !enabled {
            // Release both array handles together with the world-specific palette.
            horizon.material = None;
        }
        if !enabled {
            coverage.set_if_neq(HorizonCoverage::default());
            return;
        }
        let running = horizon.collect(&mut commands, &mut view);
        let (limit, pending) = horizon.schedule(window, running, &view);
        // A job outside the requested circle can still hold a worker slot.
        if pending == 0 && running == 0 {
            horizon.settled = Some((window, limit));
        }
        let next = coverage.approach(limit, pending, view.time.delta_secs());
        coverage.set_if_neq(next);
    }

    /// Apply completed jobs only after the eviction pass has removed obsolete work.
    fn collect(
        &mut self,
        commands: &mut Commands<'_, '_>,
        view: &mut View<'_, '_>,
    ) -> usize {
        let material = self.material(view);
        let mut running = 0;
        for (&key, tile) in &mut self.tiles {
            let Tile::Pending {
                job,
                failures,
                previous,
                resolution,
                slot,
            } = tile
            else {
                continue;
            };
            let Some(outcome) = check_ready(job) else {
                running += 1;
                continue;
            };
            *tile = match outcome.value {
                Ok(Some(BuiltTile {
                    mesh,
                    patch,
                    surface,
                })) => {
                    if let Some(old) = previous {
                        // Both resolutions produce identical shadow samples.
                        commands.entity(old.entity).try_despawn();
                    } else {
                        view.heights.replace(
                            &mut view.images,
                            key,
                            Some(patch),
                        );
                    }
                    // Queue exactly one layer before rendering the corresponding mesh.
                    let atlas = view
                        .materials
                        .get(&material)
                        .expect("live horizon arrays");
                    let target = match resolution {
                        DistantResolution::Coarse => &atlas.coarse,
                        DistantResolution::Fine => &atlas.fine,
                    };
                    let layer = *slot - Window::slots(*resolution).start;
                    view.uploads.write(ImageLayer::replace(
                        &mut view.images,
                        target,
                        layer as u32,
                        &surface,
                    ));
                    let base = key.as_vec2() * Window::EDGE;
                    let entity = commands
                        .spawn((
                            Mesh3d(view.meshes.add(mesh)),
                            MeshMaterial3d(material.clone()),
                            MeshTag::with_type::<Horizon>(*slot as u32),
                            Transform::from_xyz(base.x, 0., base.y),
                            NotShadowCaster,
                            DespawnOnExit(GameState::InGame),
                        ))
                        .id();
                    if *failures > 0 {
                        tracing::info!("recovered distant terrain tile {key}");
                    }
                    Tile::Resident(Resident {
                        entity,
                        resolution: *resolution,
                        slot: *slot,
                    })
                },
                // A valid existing tile cannot leave the coordinate domain during refinement.
                Ok(None) => previous.map_or(Tile::Unavailable, Tile::Resident),
                Err(error) => {
                    // Retry after 0.5, 1, 2, 4, 8 and 16 seconds, then probe at
                    // most once per 30 seconds while the same hole remains visible.
                    let delay =
                        Duration::from_millis(500 << (*failures).min(6))
                            .min(Duration::from_secs(30));
                    if *failures == 0 || *failures == 6 {
                        tracing::warn!(
                            "distant terrain failed for {key}, keeping fog and retrying in {delay:?}: {error}"
                        );
                    }
                    Tile::Retry {
                        previous: *previous,
                        after: view.time.elapsed().saturating_add(delay),
                        failures: failures.saturating_add(1),
                    }
                },
            };
        }
        running
    }

    /// Include every hole in the visibility limit, even while waiting to retry.
    fn schedule(
        &mut self,
        window: Window,
        running: usize,
        view: &View<'_, '_>,
    ) -> (f32, usize) {
        let mut limit = window.reach;
        let mut pending = 0;
        let mut missing = Vec::new();
        for (key, distance) in window.candidates() {
            let tile = self.tiles.get(&key);
            let previous = tile.and_then(Tile::resident);
            let desired = Window::resolution(distance, previous);
            // A stale resolution still covers the terrain. Only actual holes
            // constrain the fog while workers replace old meshes in the background.
            if previous.is_none() {
                limit = limit.min((distance - Window::APRON).max(0.));
            }
            let failures = match tile {
                Some(Tile::Unavailable) => continue,
                Some(Tile::Pending { .. }) => {
                    pending += 1;
                    continue;
                },
                Some(Tile::Resident(r)) if r.resolution == desired => continue,
                Some(Tile::Retry {
                    after, failures, ..
                }) => {
                    if view.time.elapsed() < *after {
                        pending += 1;
                        continue;
                    }
                    *failures
                },
                _ => 0,
            };
            pending += 1;
            missing.push((key, distance, failures, previous, desired));
        }
        missing.sort_unstable_by(|a, b| a.1.total_cmp(&b.1));
        let workers =
            (AsyncComputeTaskPool::get().thread_num() / 2).clamp(1, 4);
        if running >= workers || missing.is_empty() {
            return (limit, pending);
        }
        // Reserving at dispatch protects a still-visible old mesh and its
        // successor simultaneously. Failed and evicted jobs release slots
        // automatically because only live entries participate in this scan.
        let mut free = [true; Window::SLOTS];
        for tile in self.tiles.values() {
            if let Some(old) = tile.resident() {
                *free.get_mut(old.slot).expect("resident slot") = false;
            }
            if let Tile::Pending { slot, .. } = tile {
                *free.get_mut(*slot).expect("reserved slot") = false;
            }
        }
        let mut available = workers - running;
        for (key, _, failures, previous, resolution) in missing {
            let Some(slot) =
                Window::slots(resolution).find(|&i| free.get(i) == Some(&true))
            else {
                // Let a demotion release an old fine slot before scheduling another refinement.
                continue;
            };
            *free.get_mut(slot).expect("free array slot") = false;
            let generator = Generator(Arc::clone(&view.generator.0));
            let blocks = Arc::clone(&view.blocks.0);
            let job = TaskOutcome::spawn(
                tracing::debug_span!("horizon"),
                move || {
                    mesh::Painter {
                        generator: &generator,
                        blocks: &blocks,
                    }
                    .build(key, resolution)
                },
            );
            self.tiles.insert(
                key,
                Tile::Pending {
                    job,
                    failures,
                    previous,
                    resolution,
                    slot,
                },
            );
            available -= 1;
            if available == 0 {
                break;
            }
        }
        (limit, pending)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;
    use voxel_render::{FogSettings, HorizonDistance};

    /// Measure worker time and actual upload bytes without a window or a frame-rate assertion.
    #[test]
    #[ignore = "CPU and memory census of the full Ultra watershed view"]
    fn measure_horizon_tiles() {
        let rules = voxel_assets::ContentRules::load_dir(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../assets/content"),
        )
        .unwrap();
        let generator = Generator::from_settings(
            &rules.worldgen,
            &rules.blocks.0,
            Some(voxel_core::WorldSeed(20_261_128)),
        )
        .unwrap();
        let painter = mesh::Painter {
            blocks: &rules.blocks.0,
            generator: &generator,
        };
        let window = Window {
            eye: Vec2::new(-1020., 620.),
            reach: 2048.,
        };
        let mut keys: Vec<_> = window.candidates().collect();
        keys.sort_unstable_by(|a, b| a.1.total_cmp(&b.1));
        for pass in ["cold", "warm"] {
            let start = Instant::now();
            let (mut vertices, mut indices, mut bytes, mut textures) =
                (0, 0, 0, 0);
            for &(key, distance) in &keys {
                let BuiltTile { mesh, surface, .. } = painter
                    .build(key, Window::resolution(distance, None))
                    .unwrap();
                textures += surface.len();
                vertices += mesh.count_vertices();
                indices += mesh.indices().unwrap().len();
                bytes += mesh.get_vertex_buffer_size()
                    + mesh.get_index_buffer_bytes().unwrap().len();
            }
            println!(
                "{pass} {} tiles: {vertices} vertices, {indices} indices, {bytes} mesh bytes, {textures} color bytes, {:.2} ms",
                keys.len(),
                start.elapsed().as_secs_f64() * 1000.
            );
        }
    }

    /// Run the actual stream and fog publishers with only one outstanding tile.
    fn window_with_job(result: Result<Option<BuiltTile>, String>) -> App {
        let rules = voxel_assets::ContentRules::load_dir(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../assets/content"),
        )
        .unwrap();
        let generator =
            Generator::from_settings(&rules.worldgen, &rules.blocks.0, None)
                .unwrap();
        let mut app = App::new();
        let mut images = Assets::<Image>::default();
        let mut options = ShaderOptions::default();
        options.atmosphere.horizon = HorizonDistance::Short;
        app.add_plugins(bevy::app::TaskPoolPlugin::default())
            .insert_resource(generator)
            .insert_resource(rules.blocks)
            .insert_resource(HeightMap::new(&mut images))
            .insert_resource(images)
            .insert_resource(options)
            .insert_resource(SkyLight(Handle::default()))
            // Exercise the real render handles without a GPU device.
            .init_resource::<Assets<ShaderBuffer>>()
            .init_resource::<WeatherMap>()
            .insert_resource(FogBuffer(Handle::default()))
            .init_resource::<Time>()
            .init_resource::<StreamingConfig>()
            .init_resource::<Horizon>()
            .init_resource::<FogSettings>()
            .init_resource::<HorizonCoverage>()
            .init_resource::<Assets<Mesh>>()
            .init_resource::<Assets<HorizonMaterial>>()
            .add_message::<ImageLayer>()
            .add_systems(Update, (Horizon::stream, fog::publish_fog).chain());
        app.finish();
        app.cleanup();
        // Observe initial resource insertion before seeding the resident neighbours.
        app.update();
        let world = app.world_mut();
        world.spawn((GlobalTransform::IDENTITY, voxel_world::StreamingAnchor));
        let window = Window {
            eye: Vec2::ZERO,
            reach: 768.,
        };
        let mut tiles: HashMap<_, _> = window
            .candidates()
            .scan(
                (
                    Window::slots(DistantResolution::Coarse),
                    Window::slots(DistantResolution::Fine),
                ),
                |slots, (key, distance)| {
                    let resolution = Window::resolution(distance, None);
                    let slot = if resolution == DistantResolution::Fine {
                        slots.1.next()
                    } else {
                        slots.0.next()
                    }
                    .expect("fixture capacity");
                    Some((
                        key,
                        Tile::Resident(Resident {
                            entity: world.spawn_empty().id(),
                            resolution,
                            slot,
                        }),
                    ))
                },
            )
            .collect();
        let task = AsyncComputeTaskPool::get().spawn(async move {
            TaskOutcome {
                value: result,
                elapsed: Duration::ZERO,
            }
        });
        tiles.insert(
            IVec2::new(2, 0),
            Tile::Pending {
                job: task,
                previous: None,
                resolution: DistantResolution::Fine,
                slot: Window::SLOTS - 1,
                failures: 0,
            },
        );
        world.resource_mut::<Horizon>().tiles = tiles;
        app
    }

    /// Simultaneous completions share one material while their pigments remain isolated.
    #[test]
    fn completed_tiles_share_the_material_and_preserve_independent_layers() {
        let make = |color| BuiltTile {
            mesh: Mesh::from(Cuboid::default()),
            patch: std::iter::repeat_n((0, 0), HeightPatch::SIDE.pow(2))
                .collect(),
            surface: vec![color; DistantResolution::Fine.side().pow(2) * 4],
        };
        let mut app = window_with_job(Ok(Some(make(37))));
        let left = IVec2::new(2, 0);
        let right = IVec2::new(-2, 0);
        let job = AsyncComputeTaskPool::get().spawn(async move {
            TaskOutcome {
                value: Ok(Some(make(222))),
                elapsed: Duration::ZERO,
            }
        });
        app.world_mut().resource_mut::<Horizon>().tiles.insert(
            right,
            Tile::Pending {
                job,
                previous: None,
                failures: 0,
                resolution: DistantResolution::Fine,
                slot: Window::SLOTS - 2,
            },
        );
        let start = Instant::now();
        loop {
            app.update();
            if app.world().resource::<HorizonCoverage>().pending == 0 {
                break;
            }
            assert!(start.elapsed() < Duration::from_secs(5));
            std::thread::yield_now();
        }
        let world = app.world();
        let horizon = world.resource::<Horizon>();
        let materials = world.resource::<Assets<HorizonMaterial>>();
        assert_eq!(materials.len(), 1);
        let handle = horizon.material.as_ref().unwrap();
        let atlas = materials.get(handle).unwrap();
        let image = world.resource::<Assets<Image>>().get(&atlas.fine).unwrap();
        let pixels = image.data.as_deref().unwrap();
        for (key, expected) in [(left, 37), (right, 222)] {
            let tile = horizon.tiles[&key].resident().unwrap();
            assert_eq!(
                &world
                    .get::<MeshMaterial3d<HorizonMaterial>>(tile.entity)
                    .unwrap()
                    .0,
                handle
            );
            let tag = world.get::<MeshTag>(tile.entity).unwrap().value as usize;
            assert_eq!(tag, tile.slot);
            let layer = tag - Window::COARSE_LAYERS;
            let size = 4 * DistantResolution::Fine.side().pow(2);
            assert!(
                pixels[layer * size..(layer + 1) * size]
                    .iter()
                    .all(|&c| c == expected)
            );
        }
    }

    /// Upper-bound a continuum of camera offsets. Each square is contained
    /// by a circle around its center enlarged by the square's half diagonal.
    #[test]
    fn arrays_cover_every_ultra_window_and_fine_retention_circle() {
        let divisions = 64;
        let step = Window::EDGE / divisions as f32;
        for x in 0..divisions {
            for z in 0..divisions {
                let eye = (Vec2::new(x as f32, z as f32) + 0.5) * step;
                let epsilon = step * std::f32::consts::FRAC_1_SQRT_2;
                let window = Window {
                    eye,
                    reach: HorizonDistance::VeryLong.blocks() as f32 + epsilon,
                };
                let mut all = 0;
                let mut fine = 0;
                for (_, distance) in window.candidates() {
                    all += 1;
                    fine += usize::from(
                        distance
                            <= Window::DETAIL_END + Window::KEEP_FINE + epsilon,
                    );
                }
                assert!(all <= Window::COARSE_LAYERS, "{eye}: {all}");
                assert!(fine <= Window::FINE_LAYERS, "{eye}: {fine}");
            }
        }
    }

    /// A caught worker error keeps the hole hidden until a successful retry.
    #[test]
    fn stationary_eye_recovers_from_a_failed_job() {
        let mut app = window_with_job(Err("worker error".into()));
        let key = IVec2::new(2, 0);
        let start = Instant::now();
        loop {
            app.update();
            if !matches!(
                app.world().resource::<Horizon>().tiles.get(&key),
                Some(Tile::Pending { .. })
            ) {
                break;
            }
            assert!(start.elapsed() < Duration::from_secs(5));
            std::thread::yield_now();
        }
        app.world_mut()
            .resource_mut::<Time>()
            .advance_by(Duration::from_millis(100));
        app.update();
        assert!(!matches!(
            app.world().resource::<Horizon>().tiles.get(&key),
            Some(Tile::Pending { .. })
        ));
        assert_eq!(app.world().resource::<HorizonCoverage>().pending, 1);
        app.world_mut()
            .resource_mut::<Time>()
            .advance_by(Duration::from_secs(1));
        app.update();
        assert!(
            (app.world().resource::<FogSettings>().border.end - 464.).abs()
                < 0.01
        );
        assert!(matches!(
            app.world().resource::<Horizon>().tiles.get(&key),
            Some(Tile::Pending { .. })
        ));
        while !matches!(
            app.world().resource::<Horizon>().tiles.get(&key),
            Some(Tile::Resident(_))
        ) {
            assert!(start.elapsed() < Duration::from_secs(10));
            std::thread::yield_now();
            app.update();
        }
        let coverage = *app.world().resource::<HorizonCoverage>();
        assert_eq!(coverage.pending, 0);
        assert!((coverage.distance - 768.).abs() < 0.01);
    }

    /// Prolonged failures saturate the retry counter and still get another
    /// chance after a cooldown without exposing a hole in the landscape.
    #[test]
    fn persistent_failures_wait_for_the_capped_cooldown() {
        let mut app = window_with_job(Err("repeated error".into()));
        let key = IVec2::new(2, 0);
        let mut horizon = app.world_mut().resource_mut::<Horizon>();
        let Some(Tile::Pending { failures, .. }) = horizon.tiles.get_mut(&key)
        else {
            unreachable!("test tile starts pending")
        };
        *failures = u8::MAX;
        let start = Instant::now();
        loop {
            app.update();
            if let Some(Tile::Retry {
                after, failures, ..
            }) = app.world().resource::<Horizon>().tiles.get(&key)
            {
                assert_eq!(*failures, u8::MAX);
                assert_eq!(*after, Duration::from_secs(30));
                break;
            }
            assert!(start.elapsed() < Duration::from_secs(5));
            std::thread::yield_now();
        }
        for elapsed in [29, 1] {
            app.world_mut()
                .resource_mut::<Time>()
                .advance_by(Duration::from_secs(elapsed));
            app.update();
            let horizon = app.world().resource::<Horizon>();
            let pending =
                matches!(horizon.tiles.get(&key), Some(Tile::Pending { .. }));
            assert_eq!(pending, elapsed == 1);
            let coverage = app.world().resource::<HorizonCoverage>();
            assert_eq!(coverage.pending, 1);
            assert!((coverage.distance - 464.).abs() < 0.01);
        }
    }

    /// Out-of-domain tiles must not spin up workers or dirty the map.
    #[test]
    fn unavailable_tiles_remain_fogged_without_repeated_uploads() {
        let mut app = window_with_job(Ok(None));
        let start = Instant::now();
        loop {
            app.world_mut()
                .resource_mut::<Time>()
                .advance_by(Duration::from_millis(50));
            app.update();
            if app.world().resource::<HorizonCoverage>().pending == 0 {
                break;
            }
            assert!(start.elapsed() < Duration::from_secs(5));
            std::thread::yield_now();
        }
        let changed = app.world().resource_ref::<HeightMap>().last_changed();
        for _ in 0..15 {
            app.update();
        }
        app.world_mut()
            .resource_mut::<Time>()
            .advance_by(Duration::from_secs(120));
        app.update();
        assert_eq!(app.world().resource::<HorizonCoverage>().pending, 0);
        assert!(
            (app.world().resource::<FogSettings>().border.end - 464.).abs()
                < 0.01
        );
        assert_eq!(
            app.world().resource_ref::<HeightMap>().last_changed(),
            changed
        );
    }

    /// Changing density should neither expose a hole nor retract the fog while a job runs.
    #[test]
    fn a_refinement_keeps_the_previous_mesh_and_uses_hysteresis() {
        let mut app = window_with_job(Err("transient".into()));
        let key = IVec2::new(2, 0);
        let entity = app.world_mut().spawn_empty().id();
        let previous = Resident {
            entity,
            resolution: DistantResolution::Coarse,
            slot: Window::COARSE_LAYERS - 1,
        };
        let mut horizon = app.world_mut().resource_mut::<Horizon>();
        horizon.tiles.insert(key, Tile::Resident(previous));
        app.world_mut()
            .resource_mut::<Time>()
            .advance_by(Duration::from_secs(1));
        app.update();
        let tile = &app.world().resource::<Horizon>().tiles[&key];
        assert_eq!(tile.resident().unwrap().entity, entity);
        assert!(matches!(
            tile,
            Tile::Pending {
                resolution: DistantResolution::Fine,
                ..
            }
        ));
        let coverage = app.world().resource::<HorizonCoverage>();
        assert_eq!(coverage.pending, 1);
        assert!((coverage.distance - 768.).abs() < 0.01);
        let finer = Resident {
            entity,
            resolution: DistantResolution::Fine,
            slot: Window::SLOTS - 1,
        };
        assert_eq!(
            Window::resolution(800., Some(previous)),
            DistantResolution::Coarse
        );
        assert_eq!(
            Window::resolution(800., Some(finer)),
            DistantResolution::Fine
        );
        assert_eq!(
            Window::resolution(913., Some(finer)),
            DistantResolution::Coarse
        );
    }

    /// A diagonal corner can be the nearest missing tile even when its center
    /// is outside the circular view. Exercise both sides of negative edges.
    #[test]
    fn distant_window_covers_every_intersecting_tile() {
        for x in [-513., -256., -0.5, 0., 255.9, 256.] {
            let window = Window {
                eye: Vec2::new(x, -17.),
                reach: 1024.,
            };
            let visible: HashMap<_, _> = window.candidates().collect();
            for z in -10..=10 {
                for x in -10..=10 {
                    let key = IVec2::new(x, z);
                    let d = window.distance(key);
                    if d < window.reach + Window::APRON {
                        assert!(
                            visible.contains_key(&key),
                            "missing {key} at {d}"
                        );
                    }
                }
            }
            assert!(visible.len() < 96);
        }
    }

    /// Opening the far field is gradual; a missing tile can never leave a hole for a frame.
    #[test]
    fn fog_recovers_gradually_and_shrinks_immediately() {
        let a = HorizonCoverage::default().approach(768., 12, 0.25);
        assert!((a.distance - 240.).abs() < f32::EPSILON);
        let b = a.approach(0., 42, 0.01);
        assert_eq!(
            b,
            HorizonCoverage {
                distance: 0.,
                pending: 42
            }
        );
        let c = b.approach(768., 0, 1.);
        assert!((c.distance - 768.).abs() < f32::EPSILON);
    }
}
