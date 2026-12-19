//! Extend the view beyond the authoritative voxel ring without asking the server
//! for any new chunks. The fog follows the nearest unfinished tile, in every direction.
// Player silhouettes have a different lifetime from natural terrain.
mod landmarks;
mod mesh;
mod proxies;
mod transition;

use crate::{eye::RenderAnchor, fog};
use bevy::{
    asset::RenderAssetUsages,
    ecs::system::SystemParam,
    image::{ImageSampler, TextureFormatPixelInfo},
    light::NotShadowCaster,
    mesh::{MeshTag, MeshVertexBufferLayoutRef},
    pbr::{MaterialPipeline, MaterialPipelineKey},
    prelude::*,
    render::{
        render_resource::{
            AsBindGroup, Extent3d, RenderPipelineDescriptor,
            SpecializedMeshPipelineError, TextureDimension, TextureFormat,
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
    TerrainFeatures, WeatherMap,
};
use voxel_world::{
    DistantResolution, DistantTile, Generator, Rock, StreamingConfig,
    TaskOutcome,
};

pub(super) struct HorizonPlugin;

impl Plugin for HorizonPlugin {
    /// Only rendering clients have the shared sky and fog buffers.
    fn build(&self, app: &mut App) {
        if app.get_sub_app(bevy::render::RenderApp).is_none() {
            return;
        }
        app.add_plugins(HorizonMaterials)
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

/// Keep coplanar face ownership attached to the material, including standalone renderers.
struct HorizonMaterials;

impl Plugin for HorizonMaterials {
    /// Resolve all newly arrived batches before the mesh assets are extracted for drawing.
    fn build(&self, app: &mut App) {
        app.add_plugins(MaterialPlugin::<HorizonMaterial>::default());
        // Resolve both tracked and untracked edits after the asset flush, before Bevy
        // propagates changed mesh handles to material, bounds and extraction systems.
        app.add_systems(
            PostUpdate,
            proxies::ProxyBatches::sync
                .after(bevy::asset::AssetEventSystems)
                .before(bevy::mesh::mark_3d_meshes_as_changed_if_their_assets_changed)
                .before(bevy::camera::visibility::VisibilitySystems::CalculateBounds),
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
#[bind_group_data(TerrainFeatures)]
struct HorizonMaterial {
    // Reuse the near lighting and fog variants without coupling tile lifetime to shader changes.
    features: TerrainFeatures,
    // The second vector carries the shared tile size, grid pitches and detail fade.
    #[uniform(100)]
    overlap: Vec4,
    #[uniform(100)]
    grid: Vec4,
    // Keep integral elevations exact until the shader starts the shadow march.
    #[uniform(100)]
    shadow_peak: i32,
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
    // Integer loads keep rock indices discrete. Both grids address the same linear palette.
    #[texture(133, dimension = "2d_array", sample_type = "u_int")]
    coarse_rocks: Handle<Image>,
    #[texture(134, dimension = "2d_array", sample_type = "u_int")]
    fine_rocks: Handle<Image>,
    #[uniform(136)]
    rock_colors: [Vec4; Rock::ALL.len()],
    #[texture(128)]
    strata: Handle<Image>,
    // Reuse the existing one-texel mip for otherwise untinted building blocks.
    #[texture(129, dimension = "2d_array")]
    #[builder(default)]
    block_array: Option<Handle<Image>>,
    // Landmark vertices resolve logical frames before loading the final mip of either array.
    #[texture(132, dimension = "2d_array")]
    #[builder(default)]
    extra_array: Option<Handle<Image>>,
    #[storage(135, read_only, visibility(vertex))]
    animations: Handle<ShaderBuffer>,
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

impl From<&HorizonMaterial> for TerrainFeatures {
    /// Only lighting and fog options change the compiled horizon shader.
    fn from(material: &HorizonMaterial) -> Self {
        material.features
    }
}

impl HorizonMaterial {
    /// Translate the mesh tag once so pigments and cuts always replace the same array layer.
    fn replacement_layers(
        &self,
        images: &mut Assets<Image>,
        slot: usize,
        surface: &[u8],
        rocks: &[u8],
    ) -> [ImageLayer; 2] {
        let (paint, geology, layer) = if slot < Window::COARSE_LAYERS {
            (&self.coarse, &self.coarse_rocks, slot)
        } else {
            (&self.fine, &self.fine_rocks, slot - Window::COARSE_LAYERS)
        };
        [
            ImageLayer::replace(images, paint, layer as u32, surface),
            ImageLayer::replace(images, geology, layer as u32, rocks),
        ]
    }
}

impl Material for HorizonMaterial {
    /// Select the same BRDF and fog layers as the resident chunks.
    fn specialize(
        _: &MaterialPipeline,
        descriptor: &mut RenderPipelineDescriptor,
        _: &MeshVertexBufferLayoutRef,
        key: MaterialPipelineKey<Self>,
    ) -> Result<(), SpecializedMeshPipelineError> {
        key.bind_group_data.specialize(descriptor);
        // Both stages parse the same WESL module, including the bounded
        // shadow march that uses the rolling height map's upper limit.
        descriptor.vertex.shader_defs.push("DISTANT_TERRAIN".into());
        if let Some(fragment) = &mut descriptor.fragment {
            fragment.shader_defs.push("DISTANT_TERRAIN".into());
        }
        Ok(())
    }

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
#[derive(TypedBuilder)]
struct BuiltTile {
    mesh: Mesh,
    // Keep only the compact rebuild inputs after the tile leaves the main world.
    #[builder(default)]
    canopies: proxies::Canopies,
    patch: HeightPatch,
    surface: Vec<u8>,
    rocks: Vec<u8>,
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
    // Texture-free scenes still need one valid animation entry for their fallback image.
    buffers: ResMut<'w, Assets<ShaderBuffer>>,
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

    /// Allocate matching color and rock slots, filtering only the sRGB pigments.
    fn surface_array(
        images: &mut Assets<Image>,
        resolution: DistantResolution,
        format: TextureFormat,
    ) -> Handle<Image> {
        let side = resolution.side();
        let layers = Window::slots(resolution).len();
        let bytes = format.pixel_size().expect("uncompressed horizon texels");
        let mut image = Image::new(
            Extent3d {
                width: side as u32,
                height: side as u32,
                depth_or_array_layers: layers as u32,
            },
            TextureDimension::D2,
            vec![0; side * side * layers * bytes],
            format,
            RenderAssetUsages::all(),
        );
        image.sampler = if format == TextureFormat::Rgba16Uint {
            ImageSampler::nearest()
        } else {
            ImageSampler::linear()
        };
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
            // Changing a lighting option must also update an already settled view.
            if (view.config.is_changed() || view.settings.is_changed())
                && let Some(mut material) = view.materials.get_mut(handle)
            {
                let features = TerrainFeatures::from(view.settings.features());
                if material.overlap != overlap || material.features != features
                {
                    material.overlap = overlap;
                    material.features = features;
                }
            }
            return handle.clone();
        }
        tracing::info!(
            "streaming distant terrain for seed {} to {} blocks",
            view.generator.config().seed,
            view.settings.atmosphere.horizon.blocks()
        );
        // Both kinds of cliffs use the same logical mip table as each worker tile.
        let painter = mesh::Painter {
            generator: &view.generator,
            blocks: &view.blocks.0,
            albedos: view.textures.as_ref().map_or(&[], |t| &t.layer_albedos),
        };
        let strata = view.images.add(painter.strata());
        // Bevy supplies fallback images for optional textures, but storage buffers are required.
        let animations = view.textures.as_ref().map_or_else(
            || {
                view.buffers.add(ShaderBuffer::new(
                    vec![[1_u32, 1]],
                    RenderAssetUsages::RENDER_WORLD,
                ))
            },
            |textures| textures.animations.clone(),
        );
        let handle = view.materials.add(
            HorizonMaterial::builder()
                .features(view.settings.features().into())
                .overlap(overlap)
                .grid(Vec4::new(
                    Window::EDGE,
                    DistantResolution::Coarse.step() as f32,
                    DistantResolution::Fine.step() as f32,
                    Window::DETAIL_START,
                ))
                .shadow_peak(view.heights.peak())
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
                    TextureFormat::Rgba8UnormSrgb,
                ))
                .fine(Self::surface_array(
                    &mut view.images,
                    DistantResolution::Fine,
                    TextureFormat::Rgba8UnormSrgb,
                ))
                .coarse_rocks(Self::surface_array(
                    &mut view.images,
                    DistantResolution::Coarse,
                    TextureFormat::Rgba16Uint,
                ))
                .fine_rocks(Self::surface_array(
                    &mut view.images,
                    DistantResolution::Fine,
                    TextureFormat::Rgba16Uint,
                ))
                .rock_colors(painter.rock_colors())
                .strata(strata)
                .block_array(
                    view.textures
                        .as_ref()
                        .map(|textures| textures.array.clone()),
                )
                .extra_array(
                    view.textures
                        .as_ref()
                        .map(|textures| textures.extra().clone()),
                )
                .animations(animations)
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
            // The near material may have recompiled while the camera was at rest.
            && !view.settings.is_changed()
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
            // Release the surface and rock arrays together with the world-specific palette.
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
                    canopies,
                    patch,
                    surface,
                    rocks,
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
                    // Queue both layers under the same mesh tag before publishing a replacement.
                    let atlas = view
                        .materials
                        .get(&material)
                        .expect("live horizon arrays");
                    view.uploads.write_batch(atlas.replacement_layers(
                        &mut view.images,
                        *slot,
                        &surface,
                        &rocks,
                    ));
                    let base = key.as_vec2() * Window::EDGE;
                    let entity = commands
                        .spawn((
                            // The matching coverage data must follow every promoted or replaced tile.
                            canopies,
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
        // Publish a new shadow bound only after all evictions and uploads.
        // Most patches do not move the peak, so avoid invalidating the material.
        if view.heights.is_changed()
            && let Some(mut atlas) = view.materials.get_mut(&material)
        {
            let peak = view.heights.peak();
            if peak != atlas.shadow_peak {
                atlas.shadow_peak = peak;
            }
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
            // Share only the compact CPU palette, without retaining any GPU handles.
            let albedos =
                view.textures.as_ref().map(|t| Arc::clone(&t.layer_albedos));
            let job = TaskOutcome::spawn(
                tracing::debug_span!("horizon"),
                move || {
                    mesh::Painter {
                        generator: &generator,
                        blocks: &blocks,
                        albedos: albedos.as_deref().unwrap_or_default(),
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
    use bevy::{
        app::PluginsState,
        camera::{Exposure, RenderTarget, ScalingMode},
        core_pipeline::tonemapping::{DebandDither, Tonemapping},
        ecs::system::RunSystemOnce,
        render::{
            RenderApp, RenderPlugin,
            pipelined_rendering::PipelinedRenderingPlugin,
            render_asset::RenderAssets,
            render_resource::{
                BindGroupEntries, BindGroupLayoutDescriptor,
                BindGroupLayoutEntries, Buffer, BufferDescriptor, BufferUsages,
                CachedComputePipelineId, ComputePassDescriptor,
                ComputePipelineDescriptor, MapMode, PipelineCache, PollType,
                ShaderStages, TextureUsages,
            },
            renderer::{RenderAdapter, RenderAdapterInfo, RenderDevice},
            renderer::{RenderContext, ViewQuery},
            settings::{WgpuFeatures, WgpuLimits, WgpuSettings},
            storage::GpuShaderBuffer,
            texture::GpuImage,
            view::ViewDepthStencilTexture,
            view::screenshot::{Screenshot, ScreenshotCaptured},
        },
        time::TimeUpdateStrategy,
        window::ExitCondition,
        winit::WinitPlugin,
    };
    use std::time::Instant;
    use voxel_assets::{
        BlockTextures, ContentFailure, TexturePages, VoxelAssetsPlugin,
        WorldgenSettings,
    };
    use voxel_core::AfterLoading;
    use voxel_render::{
        EyeAdaptation, FogSettings, HorizonDistance, VoxelRenderPlugin,
    };

    /// Share the constrained offscreen renderer between the landmark and ground readbacks.
    pub(super) struct HorizonScene {
        app: App,
        target: Handle<Image>,
        shader: Handle<Shader>,
    }

    impl HorizonScene {
        /// Match the game feature set while limiting the device to 256 array layers.
        pub(super) fn new() -> Self {
            let mut app = App::new();
            // All offscreen checks in this process share one tracing subscriber.
            static LOGGING: std::sync::Once = std::sync::Once::new();
            LOGGING.call_once(|| {
                app.add_plugins(bevy::log::LogPlugin::default());
            });
            let deadline = Instant::now() + Duration::from_secs(90);
            app.add_plugins(
                DefaultPlugins
                    .set(AssetPlugin {
                        file_path: concat!(
                            env!("CARGO_MANIFEST_DIR"),
                            "/../../assets"
                        )
                        .into(),
                        ..default()
                    })
                    .set(WindowPlugin {
                        primary_window: None,
                        exit_condition: ExitCondition::DontExit,
                        ..default()
                    })
                    .set(RenderPlugin {
                        render_creation: WgpuSettings {
                            disabled_features: Some(
                                WgpuFeatures::TEXTURE_BINDING_ARRAY,
                            ),
                            constrained_limits: Some(WgpuLimits {
                                max_texture_array_layers: 256,
                                ..WgpuLimits::unlimited()
                            }),
                            ..default()
                        }
                        .into(),
                        synchronous_pipeline_compilation: true,
                        ..default()
                    })
                    .disable::<bevy::log::LogPlugin>()
                    .disable::<WinitPlugin>()
                    .disable::<PipelinedRenderingPlugin>(),
            )
            .add_plugins((
                VoxelAssetsPlugin,
                VoxelRenderPlugin,
                // Use the same proxy assembly as the streaming renderer.
                HorizonMaterials,
            ))
            .insert_resource(AfterLoading(GameState::Title))
            .insert_resource(TimeUpdateStrategy::ManualDuration(
                Duration::ZERO,
            ));
            while app.plugins_state() == PluginsState::Adding {
                assert!(
                    Instant::now() < deadline,
                    "GPU initialization timed out"
                );
                bevy::tasks::tick_global_task_pools_on_main_thread();
            }
            app.finish();
            app.cleanup();
            let mut target = Image::new_target_texture(
                64,
                64,
                TextureFormat::Rgba8UnormSrgb,
                None,
            );
            target.texture_descriptor.usage |= TextureUsages::COPY_SRC;
            let target =
                app.world_mut().resource_mut::<Assets<Image>>().add(target);
            let shader = app
                .world()
                .resource::<AssetServer>()
                .load::<Shader>("shaders/horizon.wesl");

            let mut scene = Self {
                app,
                target,
                shader,
            };
            scene.check_stock_upload();
            scene.spawn_walls();
            scene
        }

        /// Verify resident GPU textures after the real pack's device-aware client assembly.
        fn check_stock_upload(&mut self) {
            let app = &mut self.app;
            let deadline = Instant::now() + Duration::from_secs(60);
            loop {
                app.update();
                assert!(
                    Instant::now() < deadline,
                    "stock pack upload timed out"
                );
                assert!(!app.world().contains_resource::<ContentFailure>());
                let Some(pack) = app.world().get_resource::<BlockTextures>()
                else {
                    continue;
                };
                let render = app.sub_app(RenderApp).world();
                let uploaded = render.resource::<RenderAssets<GpuImage>>();
                let [Some(first), Some(rest), Some(flow)] =
                    [&pack.array, pack.extra(), &pack.fluid_array]
                        .map(|handle| uploaded.get(handle))
                else {
                    continue;
                };
                // Both shader tables remain indexed by the full logical layer number.
                let buffers =
                    render.resource::<RenderAssets<GpuShaderBuffer>>();
                let [Some(animation), Some(emission)] =
                    [&pack.animations, &pack.emission]
                        .map(|handle| buffers.get(handle))
                else {
                    continue;
                };
                assert_eq!(
                    [animation, emission].map(|table| table.buffer.size()),
                    [400 * 8; 2]
                );
                assert_eq!(
                    flow.texture.size(),
                    Extent3d {
                        width: 64,
                        height: 64,
                        depth_or_array_layers: 32,
                    }
                );
                assert_eq!(
                    [first, rest].map(|p| p.texture.mip_level_count()),
                    [6; 2]
                );
                let counts = [first, rest]
                    .map(|gpu| gpu.texture.size().depth_or_array_layers);
                let world = app.world();
                let adapter = world.resource::<RenderAdapter>().limits();
                let device = world.resource::<RenderDevice>().limits();
                eprintln!(
                    "landmarks on {}: adapter layers={}, side={}, device layers={}, side={}, stock GPU layers={counts:?}",
                    world.resource::<RenderAdapterInfo>().name,
                    adapter.max_texture_array_layers,
                    adapter.max_texture_dimension_2d,
                    device.max_texture_array_layers,
                    device.max_texture_dimension_2d
                );
                assert_eq!(device.max_texture_array_layers, 256);
                assert_eq!(counts, [256, 144]);
                assert_eq!(pack.layer_animations.len(), 400);
                break;
            }
        }

        /// Build two walls using the production mesh encoding, material owner and camera.
        fn spawn_walls(&mut self) {
            // Blue at every finer level catches an accidental base-mip load. One wall crosses
            // bindings and the other crosses cells within the packed second binding.
            let mut image = Image::new_uninit(
                Extent3d {
                    width: 4,
                    height: 4,
                    depth_or_array_layers: 400,
                },
                TextureDimension::D2,
                TextureFormat::Rgba8UnormSrgb,
                RenderAssetUsages::RENDER_WORLD,
            );
            image.texture_descriptor.mip_level_count = 3;
            let mut pixels = [0, 0, 255, 255].repeat(400 * 21);
            let mut table = vec![[1_u32, 1]; 400];
            let mut geometry = mesh::Geometry::default();
            for (x, base) in [(0, 127), (1, 255)] {
                table[base] = [2, 100];
                table[base + 1] = [2, 100];
                // Different colors at slice zero distinguish the two grid cells on frame one.
                let mut colors = [[255, 0, 0, 255], [0, 255, 0, 255]];
                if x == 1 {
                    colors.reverse();
                }
                for (frame, color) in colors.into_iter().enumerate() {
                    let offset = ((base + frame) * 21 + 20) * 4;
                    pixels[offset..offset + 4].copy_from_slice(&color);
                }
                geometry.landmark_face(
                    IVec3::X * x,
                    voxel_block::Face::South,
                    Vec3::ONE.extend(mesh::TEXTURED_WALL + base as f32),
                );
            }
            // Keep the shipped marble brick and shale cobble pigments for the colliding pair.
            let stock = self.app.world().resource::<BlockTextures>();
            for layer in [105, 234] {
                let offset = (layer * 21 + 20) * 4;
                pixels[offset..offset + 3]
                    .copy_from_slice(&stock.layer_albedos[layer]);
            }
            // Keep the near wall green at every mip so both sides of a paired cut are measurable.
            for texel in
                pixels[255 * 21 * 4..256 * 21 * 4].as_chunks_mut::<4>().0
            {
                texel.copy_from_slice(&[0, 255, 0, 255]);
            }
            image.data = Some(pixels);
            let pages = TexturePages::split(image, 128, 8192).unwrap();
            let world = self.app.world_mut();
            let mut images = world.resource_mut::<Assets<Image>>();
            let heights = HeightMap::new(&mut images);
            let array = images.add(pages.first);
            let extra = images.add(pages.rest.unwrap());
            let mut buffers = world.resource_mut::<Assets<ShaderBuffer>>();
            let sky = SkyLight::new(&mut buffers);
            let fog = FogBuffer::new(&mut buffers);
            let animations = buffers
                .add(ShaderBuffer::new(table, RenderAssetUsages::RENDER_WORLD));
            let mut pack = world.resource_mut::<BlockTextures>();
            pack.array = array;
            pack.extra_array = Some(extra);
            pack.animations = animations;
            let generator = Generator::from_settings(
                world.resource::<WorldgenSettings>(),
                &world.resource::<Blocks>().0,
                None,
            )
            .unwrap();
            world.insert_resource(generator);
            world.insert_resource(heights);
            world.insert_resource(sky);
            world.insert_resource(fog);
            // Keep the slope readbacks on opposite sides of the clearance fade
            // even if the game's default viewing distance changes.
            world
                .insert_resource(StreamingConfig::builder().radius(12).build());
            // Start on the same glossy response as the high-quality flight;
            // ShaderOptions::default() selects the cheaper Lambert preset.
            world.insert_resource(voxel_render::ShaderProfile::High.options());
            // Build through the production material owner, including the optional pack bindings.
            let material = world
                .run_system_once(|mut view: View<'_, '_>| {
                    Horizon::default().material(&mut view)
                })
                .unwrap();
            world.remove_resource::<ShaderOptions>();
            let walls = world
                .resource_mut::<Assets<Mesh>>()
                .add(Mesh::from(geometry));
            world.spawn((
                Mesh3d(walls),
                MeshMaterial3d(material),
                MeshTag::new(0),
            ));
            world.spawn((
                Camera3d::default(),
                Camera {
                    clear_color: ClearColorConfig::Custom(Color::BLACK),
                    ..default()
                },
                Projection::Orthographic(OrthographicProjection {
                    scaling_mode: ScalingMode::FixedVertical {
                        viewport_height: 2.,
                    },
                    ..OrthographicProjection::default_3d()
                }),
                Transform::from_xyz(1., 0.5, 2.5),
                Exposure {
                    ev100: EyeAdaptation::BASE_EV,
                },
                Tonemapping::None,
                DebandDither::Disabled,
                Msaa::Off,
                RenderTarget::Image(self.target.clone().into()),
            ));
        }

        /// Replace the walls with a real ground mesh and isolate the three rock slots from lighting.
        pub(super) fn show_slope(
            &mut self,
            mesh: Mesh,
            resolution: DistantResolution,
            rocks: &[u8],
        ) {
            let world = self.app.world_mut();
            let (entity, material) = world
                .query::<(Entity, &MeshMaterial3d<HorizonMaterial>)>()
                .single(world)
                .map(|(e, m)| (e, m.0.clone()))
                .unwrap();
            // Leave slot zero empty to catch incorrect rebasing of fine mesh tags.
            let slot = Window::slots(resolution).start + 1;
            let uploads = world.resource_scope(
                |world, mut images: Mut<'_, Assets<Image>>| {
                    let mut materials =
                        world.resource_mut::<Assets<HorizonMaterial>>();
                    let mut atlas = materials.get_mut(&material).unwrap();
                    atlas.rock_colors[Rock::Limestone as usize] = Vec4::X;
                    atlas.rock_colors[Rock::Basalt as usize] = Vec4::Y;
                    atlas.rock_colors[Rock::Andesite as usize] = Vec4::Z;
                    // A black, dry background makes partially covered samples unambiguous.
                    let surface = vec![0; resolution.side().pow(2) * 4];
                    atlas.replacement_layers(&mut images, slot, &surface, rocks)
                },
            );
            world.write_message_batch(uploads).unwrap();
            let handle = world.resource_mut::<Assets<Mesh>>().add(mesh);
            world
                .entity_mut(entity)
                .insert((Mesh3d(handle), MeshTag::new(slot as u32)));
            *world
                .query_filtered::<&mut Projection, With<Camera3d>>()
                .single_mut(world)
                .unwrap() = Projection::Orthographic(OrthographicProjection {
                scaling_mode: ScalingMode::FixedVertical {
                    viewport_height: 8.,
                },
                ..OrthographicProjection::default_3d()
            });
        }

        /// Center one pixel on X and probe within half a block of both interfaces on the slope.
        pub(super) fn slope_colors(
            &mut self,
            x: f32,
            distance: f32,
        ) -> [Vec3; 6] {
            let world = self.app.world_mut();
            let mut eye = world
                .query_filtered::<&mut Transform, With<Camera3d>>()
                .single_mut(world)
                .unwrap();
            // Mesh Y is ground + 1 and the distant lip subtracts 0.68. Each pixel spans 1/8 block.
            eye.translation = Vec3::new(x - 0.0625, 0.32, 126. + distance);
            self.colors([12, 18, 26, 45, 50, 59].map(|y| (32, y)))
        }

        /// Read selected pixels after the production pipeline and both texture arrays settle.
        fn colors<const N: usize>(
            &mut self,
            pixels: [(u32, u32); N],
        ) -> [Vec3; N] {
            let image = self.capture();
            pixels.map(|(x, y)| {
                image.get_color_at(x, y).unwrap().to_srgba().to_vec3()
            })
        }

        /// Capture the full target so rare holes between the usual probe pixels are visible.
        fn capture(&mut self) -> Image {
            // Ordinary reference shots wait for the pipeline. Edit tests bypass only this wait.
            let Self { app, shader, .. } = self;
            let deadline = Instant::now() + Duration::from_secs(60);
            let mut ready = 0;
            while ready < 3 {
                app.update();
                assert!(
                    Instant::now() < deadline,
                    "horizon pipeline timed out"
                );
                let loaded = app
                    .world()
                    .resource::<AssetServer>()
                    .is_loaded_with_dependencies(shader.id());
                let idle = app
                    .sub_app(RenderApp)
                    .world()
                    .resource::<PipelineCache>()
                    .waiting_pipelines()
                    .next()
                    .is_none();
                ready = if loaded && idle { ready + 1 } else { 0 };
            }
            self.capture_next()
        }

        /// Request the next rendered frame before any update can process a pending edit.
        fn capture_next(&mut self) -> Image {
            let Self { app, target, .. } = self;
            let deadline = Instant::now() + Duration::from_secs(60);
            let (send, receive) = std::sync::mpsc::channel();
            app.world_mut()
                .spawn(Screenshot::image(target.clone()))
                .observe(move |shot: On<'_, '_, ScreenshotCaptured>| {
                    send.send(shot.image.clone()).unwrap();
                });
            loop {
                app.update();
                assert!(
                    Instant::now() < deadline,
                    "horizon readback timed out"
                );
                if let Ok(image) = receive.try_recv() {
                    return image;
                }
            }
        }
    }

    /// Moving a mask must reveal the base in the edit frame, including a newly cut base.
    #[test]
    #[ignore = "requires a graphics adapter for immediate edit readback"]
    fn in_place_occluder_move_restores_the_first_rendered_frame() {
        let mut scene = HorizonScene::new();
        let panel = |width, layer, x| {
            Mesh::from(Rectangle::new(width, width))
                .translated_by(Vec3::new(x, 0., -200.))
                .with_inserted_attribute(
                    Mesh::ATTRIBUTE_COLOR,
                    vec![
                        Vec3::ONE
                            .extend(mesh::TEXTURED_WALL + layer)
                            .to_array();
                        4
                    ],
                )
        };
        let (camera, [base, mask]) = scene.seam_camera(
            UVec2::splat(64),
            0.0012,
            [panel(4., 255., 0.), panel(2., 127., 0.)],
        );
        // Isolate mesh publication from frustum-bound updates during the translation.
        for entity in [base, mask] {
            scene
                .app
                .world_mut()
                .entity_mut(entity)
                .insert(bevy::camera::visibility::NoFrustumCulling);
        }
        let handle = scene.app.world().get::<Mesh3d>(mask).unwrap().0.clone();
        let center = |image: Image| {
            image
                .try_into_dynamic()
                .unwrap()
                .into_rgb8()
                .get_pixel(32, 32)
                .0
        };
        for samples in [Msaa::Off, Msaa::Sample4] {
            scene.app.world_mut().entity_mut(camera).insert(samples);
            // Include a move between the regular event flush and proxy synchronization.
            for (offset, clear, late) in
                [(8., 0., false), (1.75, 1., false), (8., 1., true)]
            {
                let world = scene.app.world_mut();
                world.get_mut::<Camera>(camera).unwrap().clear_color =
                    ClearColorConfig::Custom(Color::linear_rgb(clear, 0., 1.));
                *world
                    .resource_mut::<Assets<Mesh>>()
                    .get_mut(&handle)
                    .unwrap() = panel(2., 127., 0.);
                let [r, g, b] = center(scene.capture());
                assert!(r > g && r > b, "occluder missing before edit");
                let moved = panel(2., 127., offset);
                if late {
                    let id = handle.id();
                    let mut pending = Some(moved);
                    scene.app.add_systems(
                        PostUpdate,
                        (move |mut meshes: ResMut<'_, Assets<Mesh>>| {
                            if let Some(mesh) = pending.take() {
                                *meshes.get_mut(id).unwrap() = mesh;
                            }
                        })
                        .after(bevy::asset::AssetEventSystems)
                        .before(proxies::ProxyBatches::sync),
                    );
                } else {
                    *scene
                        .app
                        .world_mut()
                        .resource_mut::<Assets<Mesh>>()
                        .get_mut(&handle)
                        .unwrap() = moved;
                }
                let first = center(scene.capture_next());
                let [r, g, b] = first;
                assert!(
                    g > r && g > b,
                    "{samples:?} offset={offset} late={late} first={first:?}"
                );
            }
        }
    }

    /// Both binding and cell transitions must fetch the final mip of the new logical frame.
    #[test]
    #[ignore = "requires a graphics adapter for landmark mip readback"]
    fn paged_landmark_frame() {
        let mut scene = HorizonScene::new();
        for (frame, expected) in [[Vec3::X, Vec3::Y], [Vec3::Y, Vec3::X]]
            .into_iter()
            .enumerate()
        {
            if frame == 1 {
                scene
                    .app
                    .insert_resource(TimeUpdateStrategy::ManualDuration(
                        Duration::from_millis(150),
                    ));
                scene.app.update();
                scene
                    .app
                    .insert_resource(TimeUpdateStrategy::ManualDuration(
                        Duration::ZERO,
                    ));
            }
            let colors = scene.colors([(16, 32), (48, 32)]);
            eprintln!(
                "landmark frame {frame}, last mip at 127 -> 128 and 255 -> 256: {colors:?}"
            );
            for (rgb, channel) in colors.into_iter().zip(expected) {
                assert!(
                    rgb.dot(channel) > 0.3
                        && rgb.cross(channel).length() < 0.05,
                    "frame {frame}: {rgb}, expected {channel}"
                );
            }
        }
    }

    impl HorizonScene {
        /// Give both wall tests the same merged near geometry, height map and depth prepass.
        fn paired_wall(
            &mut self,
            layer: u16,
        ) -> (
            Entity,
            Handle<HorizonMaterial>,
            Handle<Mesh>,
            Handle<voxel_render::VoxelMaterial>,
        ) {
            use voxel_mesh::{MeshBuffers, PackedVertex};
            use voxel_render::MeshBuffersExt;

            let world = self.app.world_mut();
            let (entity, material) = world
                .query::<(Entity, &MeshMaterial3d<HorizonMaterial>)>()
                .single(world)
                .map(|(e, m)| (e, m.0.clone()))
                .unwrap();
            world.despawn(entity);
            world.insert_resource(StreamingConfig::builder().radius(6).build());
            world.run_schedule(OnEnter(GameState::InGame));
            let cutout = world
                .resource::<voxel_render::VoxelMaterials>()
                .cutout
                .clone();
            // InGame recreates the height map. Both sides must sample the replacement.
            let map = world.resource::<HeightMap>().image.clone();
            assert_eq!(
                world
                    .resource::<Assets<voxel_render::VoxelMaterial>>()
                    .get(&cutout)
                    .unwrap()
                    .extension
                    .heights
                    .as_ref(),
                Some(&map),
            );
            {
                let mut materials =
                    world.resource_mut::<Assets<HorizonMaterial>>();
                let mut far = materials.get_mut(&material).unwrap();
                far.overlap = Vec4::new(96., 144., 6., 704.);
                far.heights = map;
            }
            let mut image = Image::new_target_texture(
                1920,
                1080,
                TextureFormat::Rgba8UnormSrgb,
                None,
            );
            image.texture_descriptor.usage |= TextureUsages::COPY_SRC;
            self.target = world.resource_mut::<Assets<Image>>().add(image);
            let camera = world
                .query_filtered::<Entity, With<Camera3d>>()
                .single(world)
                .unwrap();
            world.entity_mut(camera).insert((
                RenderTarget::Image(self.target.clone().into()),
                Projection::Perspective(PerspectiveProjection {
                    fov: std::f32::consts::FRAC_PI_4,
                    ..default()
                }),
                bevy::core_pipeline::prepass::DepthPrepass,
            ));

            let mut buffers = MeshBuffers::builder()
                .indices(vec![0, 1, 2, 0, 2, 3])
                .build();
            for (x, y) in [(32., 32.), (0., 32.), (0., 0.), (32., 0.)] {
                buffers.push(
                    PackedVertex::builder()
                        .face(PackedVertex::face_code(Vec3::Z))
                        .position(Vec3::new(x, y, 32.))
                        .layer(layer)
                        .paint(0)
                        .light(3)
                        .uv(Vec2::new(x, y))
                        .build(),
                );
            }
            assert_eq!(buffers.clamped(), 0);
            let near = world
                .resource_mut::<Assets<Mesh>>()
                .add(buffers.into_mesh(RenderAssetUsages::all()));
            (camera, material, near, cutout)
        }

        /// Detect even a single uncovered MSAA sample by changing only the clear red channel.
        fn backgrounds(&mut self, camera: Entity) -> [Image; 2] {
            [0., 1.].map(|red| {
                self.app
                    .world_mut()
                    .get_mut::<Camera>(camera)
                    .unwrap()
                    .clear_color =
                    ClearColorConfig::Custom(Color::linear_rgb(red, 0., 1.));
                self.capture()
            })
        }
    }

    /// A night lamp can grow past its voxel but must still meet the near wall at the same cut.
    #[test]
    #[ignore = "requires a graphics adapter for midnight lamp readback"]
    fn paired_lamp_wall_adds_no_pinholes() {
        let mut scene = HorizonScene::new();
        let world = scene.app.world();
        let (layer, lamps) = mesh::Painter {
            blocks: &world.resource::<Blocks>().0,
            generator: world.resource::<Generator>(),
            albedos: &[],
        }
        .lamp_facade();
        let (camera, material, near, cutout) = scene.paired_wall(layer);
        let world = scene.app.world_mut();
        let home = Transform::from_xyz(0., 256., -160.);
        let proxy = world.resource_mut::<Assets<Mesh>>().add(lamps);
        let wall = world
            .spawn((Mesh3d(near), MeshMaterial3d(cutout), home))
            .id();
        let far = world
            .spawn((Mesh3d(proxy), MeshMaterial3d(material.clone()), home))
            .id();
        world.resource_scope(|world, mut map: Mut<'_, HeightMap>| {
            map.begin_frame();
            map.replace(
                &mut world.resource_mut::<Assets<Image>>(),
                IVec2::new(0, -1),
                Some(
                    std::iter::repeat_n((192, 0), HeightPatch::SIDE.pow(2))
                        .collect(),
                ),
            );
        });
        let sky = SkyLight(
            world
                .resource::<Assets<HorizonMaterial>>()
                .get(&material)
                .unwrap()
                .sky
                .clone(),
        );
        let mut buffers = world.resource_mut::<Assets<ShaderBuffer>>();
        sky.set(
            &mut buffers,
            &voxel_render::Daylight::default(),
            Some(voxel_core::DayTime {
                ticks: 0,
                advance: false,
            }),
            1.,
        );
        assert!(
            buffers.get(&sky.0).unwrap().cast_slice::<Vec4>().unwrap()[1].y
                < 0.1
        );
        let mut extra = 0;
        for radius in [6, 12, 14, 20] {
            let end = (radius as f32 - 1.5) * 32.;
            let distance = end - 12.;
            let world = scene.app.world_mut();
            world
                .resource_mut::<Assets<HorizonMaterial>>()
                .get_mut(&material)
                .unwrap()
                .overlap = Vec4::new(end - 48., end, radius as f32, 704.);
            world
                .entity_mut(wall)
                .insert(MeshTag::new(0x8001_0000 | radius));
            world.entity_mut(camera).insert(Transform::from_xyz(
                16.274,
                272.631,
                distance - 128.,
            ));
            // Stay two cells inside the facade at every distance.
            let pixels =
                14. * (540. / std::f32::consts::FRAC_PI_8.tan()) / distance;
            let half = u32::try_from(pixels as i32).unwrap();
            for samples in [Msaa::Off, Msaa::Sample4] {
                scene.app.world_mut().entity_mut(camera).insert(samples);
                let [full, paired] = [0, 1].map(|tag| {
                    scene
                        .app
                        .world_mut()
                        .entity_mut(far)
                        .insert(MeshTag::new(tag));
                    let [blue, pink] = scene
                        .backgrounds(camera)
                        .map(|im| im.try_into_dynamic().unwrap().into_rgb8());
                    let mut holes = std::collections::BTreeSet::new();
                    for y in 540 - half..540 + half {
                        for x in 960 - half..960 + half {
                            if blue.get_pixel(x, y) != pink.get_pixel(x, y) {
                                holes.insert((x, y));
                            }
                        }
                    }
                    holes
                });
                // The inset itself can reveal a seam. Only new holes belong to the handover.
                assert!(full.len() < (half * half) as usize);
                let missing = paired.difference(&full).count();
                eprintln!(
                    "lamp radius={radius} {samples:?} full={} extra={missing}",
                    full.len()
                );
                extra += missing;
            }
        }
        assert_eq!(extra, 0, "clear color visible only through the paired cut");
    }

    /// A merged near quad and 1,024 landmark faces per chunk must cover the same tilted cut.
    #[test]
    #[ignore = "requires a graphics adapter for paired wall readback"]
    fn paired_wall_never_exposes_the_background() {
        // The ordinary pair uses the same camera as the lamp regression.
        let mut scene = HorizonScene::new();
        let (camera, material, near, cutout) = scene.paired_wall(255);
        let world = scene.app.world_mut();
        let mut geometry = mesh::Geometry::default();
        for y in 0..32 {
            for x in 0..32 {
                geometry.landmark_face(
                    IVec3::new(x, y, 31),
                    voxel_block::Face::South,
                    Vec3::X.extend(mesh::TEXTURED_WALL + 127.),
                );
            }
        }
        let mut meshes = world.resource_mut::<Assets<Mesh>>();
        let proxy = meshes.add(Mesh::from(geometry));
        let mut chunks = Vec::new();
        for x in -2..=2 {
            for y in -2..=2 {
                let home =
                    Vec3::new((x * 32) as f32, (256 + y * 32) as f32, -160.);
                let wall = world
                    .spawn((
                        Mesh3d(near.clone()),
                        MeshMaterial3d(cutout.clone()),
                        MeshTag::new(0x8001_0006),
                    ))
                    .id();
                let landmark = world
                    .spawn((
                        Mesh3d(proxy.clone()),
                        MeshMaterial3d(material.clone()),
                        MeshTag::new(1),
                    ))
                    .id();
                chunks.push((home, [wall, landmark]));
            }
        }

        let mut leaks = 0;
        for offset in [0, -1024, -5504, 32768, 262144] {
            let world = scene.app.world_mut();
            world.resource_scope(|world, mut map: Mut<'_, HeightMap>| {
                map.begin_frame();
                for x in [-1, 0] {
                    let patch =
                        std::iter::repeat_n((192, 0), HeightPatch::SIDE.pow(2));
                    map.replace(
                        &mut world.resource_mut::<Assets<Image>>(),
                        IVec2::new(x + offset / 256, -1),
                        Some(patch.collect()),
                    );
                }
            });
            for &(home, pair) in &chunks {
                for entity in pair {
                    world.entity_mut(entity).insert(
                        Transform::from_translation(
                            home + Vec3::X * offset as f32,
                        ),
                    );
                }
            }
            for samples in [Msaa::Off, Msaa::Sample4] {
                for z in [4., 4.5] {
                    let eye = Vec3::new(offset as f32 + 16., 272., z);
                    scene
                        .app
                        .world_mut()
                        .entity_mut(camera)
                        .insert((samples, Transform::from_translation(eye)));
                    let [blue, magenta] = scene
                        .backgrounds(camera)
                        .map(|im| im.try_into_dynamic().unwrap().into_rgb8());
                    let mut missing = 0;
                    let mut near = 0;
                    let mut far = 0;
                    for y in 90..990 {
                        for x in 384..1536 {
                            let pixel = blue.get_pixel(x, y);
                            let [r, g, b] = pixel.0;
                            near += usize::from(g > r && g > b);
                            far += usize::from(r > g && r > b);
                            missing +=
                                usize::from(pixel != magenta.get_pixel(x, y));
                        }
                    }
                    eprintln!(
                        "wall x={offset} z={z} {samples:?} near={near} far={far} leaks={missing}"
                    );
                    assert!(
                        near > 100_000 && far > 100_000,
                        "missing side of the cut"
                    );
                    leaks += missing;
                }
            }
        }
        assert_eq!(leaks, 0, "clear color visible through paired wall");
    }

    /// Read every sample at the center, including MSAA depth that cannot be copied directly.
    #[derive(Resource)]
    struct ProxyDepth {
        pipelines: [CachedComputePipelineId; 2],
        depths: Buffer,
        readback: Buffer,
    }

    impl ProxyDepth {
        /// Add a test-only depth probe to the same camera that draws the proxy pair.
        fn install(app: &mut App) {
            use bevy::core_pipeline::{Core3dSystems, schedule::Core3d};
            use bevy::render::render_resource::binding_types::{
                storage_buffer, texture_depth_2d, texture_depth_2d_multisampled,
            };

            let shader = app
                .world()
                .resource::<AssetServer>()
                .load::<Shader>("shaders/tests/horizon_depth.wesl");
            let render = app.sub_app_mut(RenderApp);
            let device = render.world().resource::<RenderDevice>();
            let cache = render.world().resource::<PipelineCache>();
            let pipelines = [false, true].map(|multi| {
                let depth = if multi {
                    texture_depth_2d_multisampled()
                } else {
                    texture_depth_2d()
                };
                let layout = BindGroupLayoutDescriptor::new(
                    "proxy depth",
                    &BindGroupLayoutEntries::sequential(
                        ShaderStages::COMPUTE,
                        (depth, storage_buffer::<Vec4>(false)),
                    ),
                );
                cache.queue_compute_pipeline(ComputePipelineDescriptor {
                    layout: vec![layout],
                    shader: shader.clone(),
                    shader_defs: vec![bevy::shader::ShaderDefVal::Bool(
                        "MULTISAMPLED".into(),
                        multi,
                    )],
                    entry_point: Some("read_depth".into()),
                    ..default()
                })
            });
            let buffer = |usage| {
                device.create_buffer(&BufferDescriptor {
                    label: Some("proxy depth"),
                    size: 16,
                    usage,
                    mapped_at_creation: false,
                })
            };
            let depths = buffer(BufferUsages::STORAGE | BufferUsages::COPY_SRC);
            let readback =
                buffer(BufferUsages::MAP_READ | BufferUsages::COPY_DST);
            render
                .insert_resource(Self {
                    pipelines,
                    depths,
                    readback,
                })
                .add_systems(Core3d, Self::copy.after(Core3dSystems::MainPass));
        }

        /// Sample the opaque pass's depth without changing the color target or its coverage.
        fn copy(
            view: ViewQuery<'_, '_, (&ViewDepthStencilTexture, &Msaa)>,
            probe: Res<'_, Self>,
            cache: Res<'_, PipelineCache>,
            mut context: RenderContext<'_, '_>,
        ) {
            let (depth, msaa) = view.into_inner();
            let id = probe.pipelines[usize::from(*msaa != Msaa::Off)];
            let Some(pipeline) = cache.get_compute_pipeline(id) else {
                return;
            };
            let texture = depth
                .attachment
                .depth_stencil_views()
                .depth_only_view()
                .unwrap();
            let group = context.render_device().create_bind_group(
                "proxy depth",
                &pipeline.get_bind_group_layout(0).into(),
                &BindGroupEntries::sequential((
                    texture,
                    probe.depths.as_entire_binding(),
                )),
            );
            let encoder = context.command_encoder();
            {
                let mut pass = encoder
                    .begin_compute_pass(&ComputePassDescriptor::default());
                pass.set_pipeline(pipeline);
                pass.set_bind_group(0, &group, &[]);
                pass.dispatch_workgroups(1, 1, 1);
            }
            encoder.copy_buffer_to_buffer(
                &probe.depths,
                0,
                &probe.readback,
                0,
                16,
            );
        }

        /// Return depth bits, not a tolerance-based reconstruction of which surface won.
        fn bits(app: &App) -> [u32; 4] {
            let world = app.sub_app(RenderApp).world();
            let buffer = &world.resource::<Self>().readback;
            let slice = buffer.slice(..);
            let (send, received) = std::sync::mpsc::channel();
            slice.map_async(MapMode::Read, move |result| {
                send.send(result).unwrap()
            });
            world
                .resource::<RenderDevice>()
                .poll(PollType::wait_indefinitely())
                .unwrap();
            received.recv().unwrap().unwrap();
            let values = {
                let bytes = slice.get_mapped_range().unwrap();
                std::array::from_fn(|i| {
                    u32::from_le_bytes(bytes.as_chunks::<4>().0[i])
                })
            };
            buffer.unmap();
            values
        }
    }

    impl HorizonScene {
        /// Look through the common interior of a block wall and a lowered crown at 200 blocks.
        fn proxy_camera(&mut self) -> (Entity, Entity) {
            ProxyDepth::install(&mut self.app);
            let world = self.app.world_mut();
            let (entity, material) = world
                .query::<(Entity, &MeshMaterial3d<HorizonMaterial>)>()
                .single(world)
                .map(|(e, m)| (e, m.0.clone()))
                .unwrap();
            world
                .resource_mut::<Assets<HorizonMaterial>>()
                .get_mut(&material)
                .unwrap()
                .overlap = Vec4::new(96., 144., 6., 704.);
            let camera = world
                .query_filtered::<Entity, With<Camera3d>>()
                .single(world)
                .unwrap();
            world.entity_mut(camera).insert((
                Camera3d {
                    depth_texture_usages: (TextureUsages::RENDER_ATTACHMENT
                        | TextureUsages::TEXTURE_BINDING)
                        .into(),
                    ..default()
                },
                Transform::from_xyz(0.5, 0.16, 0.),
                Projection::Perspective(PerspectiveProjection {
                    fov: 0.0012,
                    near: 0.1,
                    ..default()
                }),
            ));
            (camera, entity)
        }

        /// Compare all output pixels and the actual depth samples with a single-source reference.
        fn proxy_image(
            &mut self,
            entity: Entity,
            mesh: Mesh,
        ) -> (Vec<u8>, [u32; 4]) {
            let world = self.app.world_mut();
            let handle = world.resource_mut::<Assets<Mesh>>().add(mesh);
            world
                .entity_mut(entity)
                .remove::<bevy::camera::primitives::Aabb>()
                .insert((Mesh3d(handle), MeshTag::new(1)));
            let pixels = self
                .capture()
                .try_into_dynamic()
                .unwrap()
                .into_rgb8()
                .into_raw();
            (pixels, ProxyDepth::bits(&self.app))
        }
    }

    /// The visible material is fixed before animation, even for pairs that used to hash alike.
    #[test]
    #[ignore = "requires a graphics adapter for coplanar proxy readback"]
    fn coplanar_proxy_winner_survives_reordering_and_animation() {
        let mut scene = HorizonScene::new();
        let (camera, entity) = scene.proxy_camera();
        let wall = |n: f32| Vec3::ONE.extend(mesh::TEXTURED_WALL + n);
        let tree =
            |v: Vec3, n: f32| (v * ((n + 0.5) / 255.)).extend(mesh::CANOPY);
        // Smaller logical layers and then static RGB break ties within each proxy class.
        let pairs = [
            ([wall(234.), wall(105.)], 1, false),
            ([wall(105.), wall(255.)], 0, false),
            ([wall(255.), wall(256.)], 0, true),
            ([tree(Vec3::X, 254.), tree(Vec3::Y, 121.)], 1, false),
            ([tree(Vec3::Y, 224.), wall(127.)], 1, true),
        ];
        let mut failures = Vec::new();
        let mut previous = Vec::new();
        for frame in 0..2 {
            if frame == 1 {
                scene
                    .app
                    .insert_resource(TimeUpdateStrategy::ManualDuration(
                        Duration::from_millis(150),
                    ));
                scene.app.update();
                scene
                    .app
                    .insert_resource(TimeUpdateStrategy::ManualDuration(
                        Duration::ZERO,
                    ));
            }
            for samples in [Msaa::Off, Msaa::Sample4] {
                scene.app.world_mut().entity_mut(camera).insert(samples);
                for (pair, expected, animated) in pairs {
                    let [a, b] = pair;
                    let [only_a, only_b, ab, ba] =
                        [&[a][..], &[b], &[a, b], &[b, a]].map(|faces| {
                            let mut geometry = mesh::Geometry::default();
                            for &color in faces {
                                geometry.landmark_face(
                                    IVec3::new(0, 0, -201),
                                    voxel_block::Face::South,
                                    color,
                                );
                            }
                            scene.proxy_image(entity, Mesh::from(geometry))
                        });
                    assert_ne!(
                        &only_a.0[..3],
                        &only_b.0[..3],
                        "indistinct pair {pair:?}"
                    );
                    let winner = if ab == only_a {
                        0
                    } else if ab == only_b {
                        1
                    } else {
                        2
                    };
                    let stable = ab == ba
                        && winner == expected
                        && ab.1.iter().all(|&z| {
                            z.abs_diff((0.1_f32 / 200.).to_bits()) <= 1
                        });
                    eprintln!(
                        "planes {samples:?} frame {frame} {pair:?} winner={winner} stable={stable} depth={:?}",
                        ab.1
                    );
                    if !stable {
                        failures.push((frame, samples, pair));
                    }
                    // A switch of the logical layer must change color only, including at 255/256.
                    let index = (samples, pair);
                    if frame == 0 {
                        previous.push((index, winner, ab));
                    } else {
                        let (_, first, old) = previous
                            .iter()
                            .find(|(key, ..)| *key == index)
                            .unwrap();
                        if winner != *first || ab.1 != old.1 {
                            failures.push((frame, samples, pair));
                        }
                        if (ab.0 != old.0) != animated {
                            failures.push((frame, samples, pair));
                        }
                    }
                }
            }
        }
        assert!(failures.is_empty(), "unstable proxy winners: {failures:?}");
    }

    /// A real separation of 0.0011 blocks must survive both orders and every depth sample.
    #[test]
    #[ignore = "requires a graphics adapter for close proxy depth"]
    fn nearest_proxy_wins_at_submillimetre_bias_extremes() {
        let mut scene = HorizonScene::new();
        let (camera, entity) = scene.proxy_camera();
        let mut failures = Vec::new();
        for samples in [Msaa::Off, Msaa::Sample4] {
            scene.app.world_mut().entity_mut(camera).insert(samples);
            let face = |distance: f32, tint: Vec3| {
                Mesh::from(Rectangle::new(12., 12.))
                    .with_inserted_attribute(
                        Mesh::ATTRIBUTE_COLOR,
                        vec![tint.extend(mesh::CANOPY).to_array(); 4],
                    )
                    .translated_by(Vec3::NEG_Z * distance)
            };
            let front = face(200., Vec3::X * (249.5 / 255.));
            let rear = face(200.0011, Vec3::Y * (252.5 / 255.));
            let expected = scene.proxy_image(entity, front.clone());
            assert!(expected.0[0] > expected.0[1]);
            for (mut first, second) in
                [(front.clone(), rear.clone()), (rear, front)]
            {
                first.merge(&second).unwrap();
                let actual = scene.proxy_image(entity, first);
                eprintln!(
                    "gap {samples:?} RGB {:?} depth {:?}",
                    &actual.0[..3],
                    actual.1.map(f32::from_bits)
                );
                if actual != expected
                    || actual.1.iter().any(|&depth| {
                        depth.abs_diff((0.1_f32 / 200.).to_bits()) > 1
                    })
                {
                    failures.push(samples);
                }
            }
        }
        assert!(
            failures.is_empty(),
            "incorrect front depth or color: {failures:?}"
        );
    }

    /// A wide cap with a diagonal crossing a square of one-cell landmark faces.
    pub(super) fn cap_and_wall(start: IVec2, side: i32) -> [Mesh; 2] {
        use voxel_block::Face;
        let mut cap = mesh::Geometry::default();
        cap.landmark_face(IVec3::ZERO, Face::Up, Vec3::Y.extend(mesh::CANOPY));
        let cap = Mesh::from(cap)
            .scaled_by(Vec3::new(13.75, 1., 13.75))
            .translated_by(Vec3::new(-6.625, 99.68, -6.3125));
        let mut wall = mesh::Geometry::default();
        for x in start.x..start.x + side {
            for z in start.y..start.y + side {
                wall.landmark_face(
                    IVec3::new(x, 99, z),
                    Face::Up,
                    Vec3::X.extend(mesh::TEXTURED_WALL + 127.),
                );
            }
        }
        [cap, Mesh::from(wall)]
    }

    impl HorizonScene {
        /// Replace the depth fixture with two independent draws on an image of known pixel scale.
        fn seam_camera(
            &mut self,
            size: UVec2,
            fov: f32,
            meshes: [Mesh; 2],
        ) -> (Entity, [Entity; 2]) {
            let (camera, old) = self.proxy_camera();
            let world = self.app.world_mut();
            let material = world
                .get::<MeshMaterial3d<HorizonMaterial>>(old)
                .unwrap()
                .0
                .clone();
            world.despawn(old);
            let mut image = Image::new_target_texture(
                size.x,
                size.y,
                TextureFormat::Rgba8UnormSrgb,
                None,
            );
            image.texture_descriptor.usage |= TextureUsages::COPY_SRC;
            self.target = world.resource_mut::<Assets<Image>>().add(image);
            world.entity_mut(camera).insert((
                RenderTarget::Image(self.target.clone().into()),
                Projection::Perspective(PerspectiveProjection {
                    fov,
                    ..default()
                }),
            ));
            let pair = meshes.map(|mesh| {
                let handle = world.resource_mut::<Assets<Mesh>>().add(mesh);
                world
                    .spawn((
                        Mesh3d(handle),
                        MeshMaterial3d(material.clone()),
                        MeshTag::new(0),
                    ))
                    .id()
            });
            (camera, pair)
        }
    }

    /// Magnify subpixel cracks on both sides of the diagonal, including at a large world offset.
    #[test]
    #[ignore = "requires a graphics adapter for projected edge readback"]
    fn oblique_tiled_landmark_covers_every_crown_sample() {
        let mut scene = HorizonScene::new();
        let (camera, pair) = scene.seam_camera(
            UVec2::new(960, 720),
            0.014,
            cap_and_wall(IVec2::splat(-1), 3),
        );
        for offset in [0., 262144.] {
            let origin = Vec3::new(offset, 0., -200.);
            for id in pair {
                scene
                    .app
                    .world_mut()
                    .entity_mut(id)
                    .insert(Transform::from_translation(origin));
            }
            for samples in [Msaa::Off, Msaa::Sample4] {
                let mut holes = 0;
                for step in 0..18 {
                    let t = step as f32;
                    let eye = origin
                        + Vec3::new(
                            87.3125 + t * 0.207,
                            258.75 - t * 0.37,
                            173.125 + t * 0.625,
                        );
                    let aim = origin + Vec3::new(0.25, 100., 0.25);
                    scene.app.world_mut().entity_mut(camera).insert((
                        samples,
                        Transform::from_translation(eye)
                            .looking_at(aim, Vec3::Y),
                    ));
                    let [blue, pink] = scene
                        .backgrounds(camera)
                        .map(|im| im.try_into_dynamic().unwrap().into_rgb8());
                    let (mut red, mut green) = (0, 0);
                    for y in 16..704 {
                        for x in 16..944 {
                            let p = blue.get_pixel(x, y);
                            holes += usize::from(p != pink.get_pixel(x, y));
                            let [r, g, b] = p.0;
                            red += usize::from(r > g && r > b);
                            green += usize::from(g > r && g > b);
                        }
                    }
                    assert!(
                        red > 1000 && green > 1000,
                        "missing wall or crown at {step}"
                    );
                }
                eprintln!("oblique origin={offset} {samples:?} holes={holes}");
                assert_eq!(holes, 0);
            }
        }
    }

    /// Real contacts for which the tile and chunk origins round a split coordinate differently.
    /// TERRAIN_REVISION 14: each block sits on a flat fine-tile crown cap whose diagonal
    /// crosses the block edge at `aim`, where naive f32 tile-local and chunk-local
    /// translations disagree.
    pub(super) const CONTACTS: [(i32, IVec3, Vec3); 3] = [
        (
            20_261_135,
            IVec3::new(423, 172, 3453),
            Vec3::new(423.72885, 173., 3453.),
        ),
        (
            20_261_178,
            IVec3::new(-61, 173, -3622),
            Vec3::new(-60.296974, 174., -3621.),
        ),
        (
            20_261_199,
            IVec3::new(-70, 180, -436),
            Vec3::new(-69., 181., -435.95078),
        ),
    ];

    /// An isolated packed crown and a real six-sided block, each in its own coordinate frame.
    pub(super) struct Contact {
        pub(super) meshes: [Mesh; 2],
        pub(super) origins: [Vec3; 2],
        pub(super) bounds: [Vec3; 2],
    }

    impl Contact {
        /// Preserve the original tile buffers and diagonal, excluding any sky-covering neighbors.
        pub(super) fn new(
            seed: i32,
            cell: IVec3,
            settings: &WorldgenSettings,
            blocks: &Blocks,
        ) -> Self {
            let generator = Generator::from_settings(
                settings,
                &blocks.0,
                Some(voxel_core::WorldSeed(seed)),
            )
            .unwrap();
            let painter = mesh::Painter {
                blocks: &blocks.0,
                generator: &generator,
                albedos: &[],
            };
            let key = cell.xz().div_euclid(IVec2::splat(DistantTile::SIZE));
            let base = (key * DistantTile::SIZE).as_vec2();
            let res = DistantResolution::Fine;
            let mut cap = painter.build(key, res).unwrap().mesh;
            let local = cell.as_vec3().xz() - base;
            let (i, top) = cap
                .triangles()
                .unwrap()
                .enumerate()
                .skip((res.side() - 1).pow(2) * 2)
                .step_by(2)
                .find(|(_, t)| {
                    let [a, b, c] = t.vertices;
                    t.vertices.iter().all(|p| {
                        (p.y - proxies::CROWN_DROP).to_bits()
                            == ((cell.y + 1) as f32).to_bits()
                    }) && a.min(b).min(c).xz().cmple(local).all()
                        && a.max(b).max(c).xz().cmpge(local + Vec2::ONE).all()
                })
                .expect("crown under the landmark");
            let [a, b, c] = top.vertices;
            let indices = cap
                .indices()
                .unwrap()
                .iter()
                .skip(3 * i)
                .take(6)
                .map(|v| v as u32)
                .collect();
            cap.insert_indices(bevy::mesh::Indices::U32(indices));
            cap.asset_usage = RenderAssetUsages::all();
            let (chunk, address) = voxel_chunk::ChunkPos::from_world(cell);
            let mut block = mesh::Geometry::default();
            for side in voxel_block::Face::ALL {
                block.landmark_face(
                    address.as_ivec3(),
                    side,
                    Vec3::X.extend(mesh::TEXTURED_WALL + 127.),
                );
            }
            Self {
                meshes: [cap, Mesh::from(block)],
                origins: [
                    Vec3::new(base.x, 0., base.y),
                    chunk.origin().as_vec3(),
                ],
                bounds: [a.min(b).min(c), a.max(b).max(c)],
            }
        }
    }

    /// Compare two clear colors while orbiting the exact breakpoint at native and magnified scale.
    #[test]
    #[ignore = "requires a graphics adapter for cross-origin seam readback"]
    fn cross_origin_crowns_keep_the_sky_covered() {
        let mut total = 0;
        for (seed, cell, aim) in CONTACTS {
            for (size, samples, poses) in [
                (UVec2::new(640, 480), Msaa::Off, 64),
                (UVec2::new(640, 480), Msaa::Sample4, 64),
                (UVec2::new(1920, 1080), Msaa::Sample4, 256),
            ] {
                let mut scene = HorizonScene::new();
                let world = scene.app.world();
                let Contact {
                    meshes,
                    origins,
                    bounds: [low, high],
                } = Contact::new(
                    seed,
                    cell,
                    world.resource(),
                    world.resource(),
                );
                let zoom = size.x == 640;
                let fov = if zoom {
                    0.00225
                } else {
                    std::f32::consts::FRAC_PI_4
                };
                let (camera, pair) = scene.seam_camera(size, fov, meshes);
                for (id, origin) in pair.into_iter().zip(origins) {
                    scene
                        .app
                        .world_mut()
                        .entity_mut(id)
                        .insert(Transform::from_translation(origin));
                }
                let (mut checked, mut holes) = (0, 0);
                for frame in 0..poses {
                    let angle = 0.25 + frame as f32 * 0.16875;
                    let eye = aim
                        + Vec3::new(
                            angle.sin() * 184.,
                            145. + (frame % 128) as f32 * 0.125,
                            angle.cos() * 184.,
                        );
                    scene.app.world_mut().entity_mut(camera).insert((
                        samples,
                        Transform::from_translation(eye)
                            .looking_at(aim, Vec3::Y),
                    ));
                    let [blue, pink] = scene
                        .backgrounds(camera)
                        .map(|im| im.try_into_dynamic().unwrap().into_rgb8());
                    let world = scene.app.world();
                    let cam = world.get::<Camera>(camera).unwrap();
                    let pose = world.get::<GlobalTransform>(camera).unwrap();
                    let inset = |x, y| {
                        let ray = cam
                            .viewport_to_world(pose, Vec2::new(x, y))
                            .unwrap();
                        let p = ray.origin
                            + ray.direction
                                * ((aim.y - ray.origin.y) / ray.direction.y)
                            - origins[0];
                        (p - low).xz().min((high - p).xz()).min_element()
                    };
                    // At high magnification the four corner rays bound the entire interior.
                    let (xs, ys) = if zoom {
                        for x in [100., 540.] {
                            for y in [80., 400.] {
                                assert!(inset(x, y) > 0.02);
                            }
                        }
                        (100..540, 80..400)
                    } else {
                        (936..984, 516..564)
                    };
                    for y in ys {
                        for x in xs.clone() {
                            // At native scale keep a full MSAA footprint inside the original cap.
                            if zoom
                                || inset(x as f32 + 0.5, y as f32 + 0.5) >= 0.26
                            {
                                checked += 1;
                                holes += usize::from(
                                    blue.get_pixel(x, y)
                                        != pink.get_pixel(x, y),
                                );
                            }
                        }
                    }
                }
                eprintln!(
                    "seed={seed} {size} {samples:?} poses={poses} checked={checked} holes={holes}"
                );
                assert!(checked > poses * 10);
                total += holes;
            }
        }
        assert_eq!(total, 0);
    }

    /// Test the original, packed fine-tile cap at the five poses that exposed sky at 1080p.
    #[test]
    #[ignore = "requires a graphics adapter for natural canopy edge readback"]
    fn natural_crown_and_block_keep_the_sky_covered() {
        let mut scene = HorizonScene::new();
        let world = scene.app.world();
        // Exercise the same untouched tile and chunk transforms as the cross-origin cases.
        let Contact {
            meshes,
            origins,
            bounds: [low, high],
        } = Contact::new(
            20_261_128,
            IVec3::new(-1511, 167, 1782),
            world.resource(),
            world.resource(),
        );
        let base = origins[0];
        let (camera, pair) = scene.seam_camera(
            UVec2::new(1920, 1080),
            std::f32::consts::FRAC_PI_4,
            meshes,
        );
        let center = base + low.midpoint(high) - Vec3::Y * 0.68;
        for (id, origin) in pair.into_iter().zip(origins) {
            scene
                .app
                .world_mut()
                .entity_mut(id)
                .insert(Transform::from_translation(origin));
        }
        for samples in [Msaa::Off, Msaa::Sample4] {
            for frame in [140, 316, 564, 738, 757] {
                let t = frame as f32;
                let angle = 0.5 + t * 0.0078125;
                let eye = center
                    + Vec3::new(
                        angle.sin() * 184.,
                        146. + t * 0.0625,
                        angle.cos() * 184.,
                    );
                scene.app.world_mut().entity_mut(camera).insert((
                    samples,
                    Transform::from_translation(eye)
                        .looking_at(center, Vec3::Y),
                ));
                let [blue, pink] = scene
                    .backgrounds(camera)
                    .map(|im| im.try_into_dynamic().unwrap().into_rgb8());
                let world = scene.app.world();
                let cam = world.get::<Camera>(camera).unwrap();
                let pose = world.get::<GlobalTransform>(camera).unwrap();
                let mut checked = 0;
                for y in 526..554 {
                    for x in 946..974 {
                        let ray = cam
                            .viewport_to_world(
                                pose,
                                Vec2::new(x as f32 + 0.5, y as f32 + 0.5),
                            )
                            .unwrap();
                        let hit = ray.origin
                            + ray.direction
                                * ((168. - ray.origin.y) / ray.direction.y)
                            - base;
                        // Leave at least one multisample footprint outside the measured region.
                        if (hit - low).xz().min((high - hit).xz()).min_element()
                            >= 0.26
                        {
                            checked += 1;
                            assert_eq!(
                                blue.get_pixel(x, y),
                                pink.get_pixel(x, y),
                                "{samples:?} frame {frame} ({x},{y})"
                            );
                        }
                    }
                }
                assert!(checked > 30, "cap outside the tested pixels");
            }
        }
    }

    /// Separate batches share only their intersection. Hiding or retiring a wall restores the crown.
    #[test]
    #[ignore = "requires a graphics adapter for overlapping proxy batches"]
    fn partial_proxy_overlap_tracks_separate_mesh_lifetimes() {
        let mut scene = HorizonScene::new();
        let (camera, entity) = scene.proxy_camera();
        let world = scene.app.world_mut();
        let material = world
            .get::<MeshMaterial3d<HorizonMaterial>>(entity)
            .unwrap()
            .0
            .clone();
        world.entity_mut(camera).insert((
            Transform::from_xyz(0.75, 0.16, 0.),
            Projection::Perspective(PerspectiveProjection {
                fov: 0.006,
                ..default()
            }),
        ));
        world.despawn(entity);
        let face = |x: f32, height: f32, tint: Vec4| {
            Mesh::from(Rectangle::new(1., height))
                .with_inserted_attribute(
                    Mesh::ATTRIBUTE_COLOR,
                    vec![tint.to_array(); 4],
                )
                .translated_by(Vec3::new(x, 0., -200.))
        };
        let mut failures = Vec::new();
        for samples in [Msaa::Off, Msaa::Sample4] {
            scene.app.world_mut().entity_mut(camera).insert(samples);
            let mut reference = None;
            for reverse in [false, true] {
                let world = scene.app.world_mut();
                let mut entities = [0, 1].map(|_| {
                    world
                        .spawn((
                            MeshMaterial3d(material.clone()),
                            MeshTag::new(1),
                        ))
                        .id()
                });
                if reverse {
                    entities.reverse();
                }
                let [tree, building] = entities;
                let mut meshes = world.resource_mut::<Assets<Mesh>>();
                let canopy = meshes.add(face(
                    0.5,
                    3.,
                    (Vec3::Y * (224.5 / 255.)).extend(mesh::CANOPY),
                ));
                let wall = meshes.add(face(
                    1.,
                    6.,
                    Vec3::ONE.extend(mesh::TEXTURED_WALL + 127.),
                ));
                for (target, mesh) in [(tree, canopy), (building, wall)] {
                    world
                        .entity_mut(target)
                        .remove::<bevy::camera::primitives::Aabb>()
                        .insert((
                            Mesh3d(mesh),
                            MeshTag::new(1),
                            Visibility::Inherited,
                        ));
                }
                let frame =
                    scene.capture().try_into_dynamic().unwrap().into_rgb8();
                // The left and right margins are covered by one source only. The wall owns the middle.
                let [left, center, right] =
                    [8, 32, 56].map(|x| frame.get_pixel(x, 32).0);
                let consistent =
                    reference.get_or_insert_with(|| frame.clone()) == &frame;
                // Exactly half of the three-square-block crown remains after clipping.
                let world = scene.app.world();
                let mesh = &world.get::<Mesh3d>(tree).unwrap().0;
                let area: f32 = world
                    .resource::<Assets<Mesh>>()
                    .get(mesh)
                    .unwrap()
                    .triangles()
                    .unwrap()
                    .map(|t| t.area())
                    .sum();
                eprintln!(
                    "partial {samples:?} {left:?} {center:?} {right:?} stable={consistent} area={area}"
                );
                if (area - 1.5).abs() > 1e-5
                    || !consistent
                    || left[1] <= left[0]
                    || center[0] <= center[1]
                    || right[0] <= right[1]
                {
                    failures.push(samples);
                }
                // Moving the wall over the whole crown must produce a valid empty draw.
                scene
                    .app
                    .world_mut()
                    .entity_mut(building)
                    .insert(Transform::from_xyz(-0.5, 0., 0.));
                let [covered] = scene.colors([(8, 32)]);
                assert!(
                    covered.x > covered.y,
                    "fully covered crown remained visible"
                );
                scene
                    .app
                    .world_mut()
                    .entity_mut(building)
                    .insert(Visibility::Hidden);
                let [visible] = scene.colors([(32, 32)]);
                assert!(
                    visible.y > visible.x,
                    "hiding a wall left a hole in the crown"
                );
                scene
                    .app
                    .world_mut()
                    .entity_mut(building)
                    .insert(Visibility::Inherited);
                let _ = scene.capture();
                scene
                    .app
                    .world_mut()
                    .entity_mut(building)
                    .remove::<Mesh3d>();
                let [restored] = scene.colors([(32, 32)]);
                assert_eq!(
                    visible, restored,
                    "removing a wall failed to restore the crown"
                );
                for e in entities {
                    scene.app.world_mut().despawn(e);
                }
            }
        }
        assert!(
            failures.is_empty(),
            "lost or ambiguous overlap: {failures:?}"
        );
    }

    /// The terrain skirt cannot pull a clipped canopy edge away from an unpaired wall.
    #[test]
    #[ignore = "requires a graphics adapter for the inner crown edge"]
    fn canopy_and_wall_share_the_clipped_edge_inside_the_skirt() {
        let mut scene = HorizonScene::new();
        let (camera, entity) = scene.proxy_camera();
        let world = scene.app.world_mut();
        let material = world
            .get::<MeshMaterial3d<HorizonMaterial>>(entity)
            .unwrap()
            .0
            .clone();
        world.despawn(entity);
        world.resource_scope(|world, mut map: Mut<'_, HeightMap>| {
            map.begin_frame();
            for x in [-1, 0] {
                map.replace(
                    &mut world.resource_mut::<Assets<Image>>(),
                    IVec2::new(x, -1),
                    Some(
                        std::iter::repeat_n((-6, 0), HeightPatch::SIDE.pow(2))
                            .collect(),
                    ),
                );
            }
        });
        // At 118 blocks the old moving skirt displaced only the crown by another 0.07 blocks.
        // Center on a sweep maximum, so the crown beneath the wall owns all exposed pixels.
        world.entity_mut(camera).insert((
            Transform::from_xyz(0., 6.5, 0.),
            Projection::Perspective(PerspectiveProjection {
                fov: 0.0012,
                ..default()
            }),
        ));
        // Keep the pre-displacement bounds inside the frustum as well.
        for (y, height, color) in [
            (7.18, 2., (Vec3::Y * (224.5 / 255.)).extend(mesh::CANOPY)),
            (7., 1., Vec3::ONE.extend(mesh::TEXTURED_WALL + 127.)),
        ] {
            let mesh = Mesh::from(Rectangle::new(1., height))
                .with_inserted_attribute(
                    Mesh::ATTRIBUTE_COLOR,
                    vec![color.to_array(); 4],
                );
            let handle = world.resource_mut::<Assets<Mesh>>().add(mesh);
            world.spawn((
                Mesh3d(handle),
                MeshMaterial3d(material.clone()),
                Transform::from_xyz(0., y, -118.),
                MeshTag::new(0),
            ));
        }
        for samples in [Msaa::Off, Msaa::Sample4] {
            scene.app.world_mut().entity_mut(camera).insert(samples);
            let frame = scene.capture().try_into_dynamic().unwrap().into_rgb8();
            let invalid = frame
                .enumerate_pixels()
                .filter(|(_, y, pixel)| {
                    let [r, g, _] = pixel.0;
                    if *y < 32 { r <= g } else { g <= r }
                })
                .count();
            eprintln!(
                "inner skirt {samples:?}: {invalid} invalid, rows {:?}",
                [0, 31, 32, 48, 63].map(|y| frame.get_pixel(32, y).0)
            );
            assert_eq!(
                invalid, 0,
                "wall and tree lost their shared edge at {samples:?}"
            );
        }
    }

    /// Overlapping crowns and landmark walls must keep the same winner in either index order.
    #[test]
    #[ignore = "requires a graphics adapter for horizon silhouette readback"]
    fn horizon_proxies_obey_the_cut_and_opaque_depth() {
        let mut scene = HorizonScene::new();
        let world = scene.app.world_mut();
        let (entity, material) = world
            .query::<(Entity, &MeshMaterial3d<HorizonMaterial>)>()
            .single(world)
            .map(|(e, m)| (e, m.0.clone()))
            .unwrap();
        world
            .resource_mut::<Assets<HorizonMaterial>>()
            .get_mut(&material)
            .unwrap()
            .overlap = Vec4::new(96., 144., 6., 704.);
        let camera = world
            .query_filtered::<Entity, With<Camera3d>>()
            .single(world)
            .unwrap();
        world.entity_mut(camera).insert((
            Transform::IDENTITY,
            Projection::Perspective(PerspectiveProjection {
                fov: 0.04,
                ..default()
            }),
        ));
        // Center the eye six blocks above a flat surface. At 132 blocks
        // the oblique cut should reveal the top before the rest of the wall.
        world.resource_scope(|world, mut map: Mut<'_, HeightMap>| {
            map.begin_frame();
            let mut images = world.resource_mut::<Assets<Image>>();
            for x in [-1, 0] {
                let ground =
                    std::iter::repeat_n((-6, 0), HeightPatch::SIDE.pow(2));
                map.replace(
                    &mut images,
                    IVec2::new(x, -1),
                    Some(ground.collect()),
                );
            }
        });
        // The two animated layers in the fixture start with opposite colors.
        for colors in [
            [Vec3::X, Vec3::Y].map(|c| c.extend(mesh::CANOPY)),
            [127., 255.]
                .map(|layer| Vec3::ONE.extend(mesh::TEXTURED_WALL + layer)),
        ] {
            let crown = colors[0].w < mesh::TEXTURED_WALL;
            for msaa in [Msaa::Off, Msaa::Sample4] {
                scene.app.world_mut().entity_mut(camera).insert(msaa);
                // The extra crown overlap fills the center at 133 blocks.
                // An exact wall must wait for its near face to leave instead.
                for (distance, gap, paired, rear) in [
                    (116., 40., true, [true; 3]),
                    (132., 40., true, [false, true, true]),
                    (133., 40., true, [false, !crown, true]),
                    (150., 40., true, [false; 3]),
                    (165., 0., true, [false; 3]),
                    // An unpaired landmark is the only representation.
                    (116., 40., false, [false; 3]),
                ] {
                    if !paired && crown {
                        continue;
                    }
                    let readings = [false, true].map(|reverse| {
                        let mut faces = [0, 1].map(|i| {
                            Mesh::from(Rectangle::new(10., 10.))
                                .with_inserted_attribute(
                                    Mesh::ATTRIBUTE_COLOR,
                                    vec![colors[i].to_array(); 4],
                                )
                                .translated_by(
                                    Vec3::NEG_Z * (distance + gap * i as f32),
                                )
                        });
                        if reverse {
                            faces.reverse();
                        }
                        let [mut first, second] = faces;
                        first.merge(&second).unwrap();
                        let world = scene.app.world_mut();
                        let handle =
                            world.resource_mut::<Assets<Mesh>>().add(first);
                        world
                            .entity_mut(entity)
                            .remove::<bevy::camera::primitives::Aabb>()
                            .insert((
                                Mesh3d(handle),
                                MeshTag::new(u32::from(paired)),
                            ));
                        scene.colors([(32, 5), (32, 32), (32, 57)])
                    });
                    assert_eq!(
                        readings[0], readings[1],
                        "{msaa:?} at {distance} gap {gap}"
                    );
                    for (row, color) in readings[0].into_iter().enumerate() {
                        assert!(
                            color.max_element() > 0.1 && color.z < 0.02,
                            "missing proxy {color}"
                        );
                        if gap > 0. {
                            assert_eq!(
                                color.y > color.x,
                                rear[row],
                                "row {row} at {distance}: {color}"
                            );
                        }
                    }
                }
            }
        }
    }

    /// The actual near texture's coarsest mip, not a white face multiplier, supplies each host.
    #[test]
    #[ignore = "requires a graphics adapter for the paged client pack"]
    fn horizon_rock_albedo_matches_the_loaded_pack() {
        use bevy::image::{CompressedImageFormats, ImageType};

        let scene = HorizonScene::new();
        let world = scene.app.world();
        let materials = world.resource::<Assets<HorizonMaterial>>();
        let (_, material) = materials.iter().next().unwrap();
        // Rebuild each texture in isolation to catch a logical layer index
        // mistaken for a physical page offset in the assembled pack.
        for rock in Rock::ALL {
            let id = format!("horizon:block/{}_raw", rock.key());
            let file = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../assets/content/assets/horizon/textures/block")
                .join(format!("{}_raw.png", rock.key()));
            let image = Image::from_buffer(
                &std::fs::read(file).unwrap(),
                ImageType::Extension("png"),
                CompressedImageFormats::NONE,
                true,
                ImageSampler::Default,
                RenderAssetUsages::all(),
            )
            .unwrap();
            let mut array = voxel_assets::TextureArrayBuilder::default();
            array.push(&id.parse().unwrap(), &image, None).unwrap();
            let data = array.finish().image.data.unwrap();
            let [r, g, b, _] = *data.last_chunk().unwrap();
            let expected = LinearRgba::from(Srgba::rgb_u8(r, g, b)).to_vec4();
            let color = material.rock_colors[rock as usize];
            assert!(
                color.abs_diff_eq(expected, 1e-5),
                "{rock:?}: {color} vs {expected}"
            );
        }
    }

    /// A flat, exposed rock receives the same incident light as a rough voxel top.
    #[test]
    #[ignore = "requires a graphics adapter for horizon light readback"]
    fn horizon_ground_tracks_directional_illuminance() {
        let mut scene = HorizonScene::new();
        let resolution = DistantResolution::Coarse;
        let ground = Plane3d::default()
            .mesh()
            .size(256., 256.)
            .build()
            .translated_by(Vec3::new(128., 0., 128.))
            .with_inserted_attribute(Mesh::ATTRIBUTE_COLOR, vec![[0.; 4]; 4]);
        // A uniform red limestone layer separates diffuse response from the
        // neutral specular highlight. No atmosphere, fog or shadow blockers.
        let rocks = [0, 0, 0, 0, 0, 0, 1, 0].repeat(resolution.side().pow(2));
        scene.show_slope(ground, resolution, &rocks);
        let world = scene.app.world_mut();
        world.insert_resource(GlobalAmbientLight::NONE);
        let center = Vec3::new(128., -0.68, 128.);
        *world
            .query_filtered::<&mut Transform, With<Camera3d>>()
            .single_mut(world)
            .unwrap() =
            Transform::from_translation(center + Vec3::new(0., 416., 416.))
                .looking_at(center, Vec3::Y);
        let sun = world
            .spawn((
                DirectionalLight::default(),
                Transform::default().looking_to(Vec3::NEG_Y, Vec3::Z),
            ))
            .id();
        let exposure = Exposure {
            ev100: EyeAdaptation::BASE_EV,
        }
        .exposure();
        // A Lambertian reflector returns irradiance / pi. Compare two
        // nonzero powers so a fixed sky contribution cancels in the delta.
        let [dim, bright] = [0.05, 0.55].map(|power| {
            scene
                .app
                .world_mut()
                .get_mut::<DirectionalLight>(sun)
                .unwrap()
                .illuminance = power * std::f32::consts::PI / exposure;
            let samples = scene.colors(std::array::from_fn::<_, 32, _>(|i| {
                (2 * i as u32, 32)
            }));
            samples
                .into_iter()
                .map(|rgb| {
                    let linear = LinearRgba::from(Srgba::from_vec3(rgb));
                    linear.red - linear.green
                })
                .sum::<f32>()
                / samples.len() as f32
        });
        assert!(
            (bright - dim - 0.5).abs() < 0.055,
            "expected half a linear unit of diffuse response, got {dim} -> {bright}"
        );
        // A live switch to Lambert must remove the white highlight without
        // uploading a new tile or changing the incident light.
        let [highlight] = scene.colors([(32, 32)]);
        let world = scene.app.world_mut();
        let handle = world
            .query::<&MeshMaterial3d<HorizonMaterial>>()
            .single(world)
            .unwrap()
            .0
            .clone();
        // Reuse the same material owner for the lighting switch and subsequent uploads.
        world.insert_resource(Horizon {
            material: Some(handle.clone()),
            ..default()
        });
        let mut options = voxel_render::ShaderProfile::High.options();
        options.lighting.terrain = voxel_render::TerrainLighting::Lambertian;
        world.insert_resource(options);
        let updated = world
            .run_system_once(
                |mut horizon: ResMut<'_, Horizon>, mut view: View<'_, '_>| {
                    horizon.material(&mut view)
                },
            )
            .unwrap();
        assert_eq!(handle, updated);
        let [matte] = scene.colors([(32, 32)]);
        assert!(
            highlight.y > 0.025 && matte.y < 0.005 && matte.x > 0.5,
            "expected the neutral highlight to vanish: {highlight} -> {matte}"
        );

        // Only the fifteenth tap, 1100 blocks to the east, reaches this ridge.
        // The fixed interior march and the border-checked march must both
        // see it, until the fog boundary actually cuts the ray short.
        let world = scene.app.world_mut();
        *world.get_mut::<Transform>(sun).unwrap() =
            Transform::default().looking_to(Vec3::new(-1., -0.35, 0.), Vec3::Y);
        world.resource_scope(|world, mut map: Mut<'_, HeightMap>| {
            map.begin_frame();
            let ridge = std::iter::repeat_n((425, 0), HeightPatch::SIDE.pow(2));
            map.replace(
                &mut world.resource_mut::<Assets<Image>>(),
                IVec2::new(4, 0),
                Some(ridge.collect()),
            );
        });
        // Exercise the production publication path on a previously empty map.
        world
            .run_system_once(
                |mut horizon: ResMut<'_, Horizon>,
                 mut commands: Commands<'_, '_>,
                 mut view: View<'_, '_>| {
                    horizon.collect(&mut commands, &mut view)
                },
            )
            .unwrap();
        assert_eq!(
            world
                .resource::<Assets<HorizonMaterial>>()
                .get(&handle)
                .unwrap()
                .shadow_peak,
            425
        );
        let fog = world.resource::<FogBuffer>().clone();
        // The middle radius places the last sample inside the one-block
        // guard band where the exact per-tap boundary check takes over.
        let edge = (5.5 * 1.46_f32.powi(14)).hypot(416.);
        let [interior, border, clipped] =
            [2048., edge + 0.5, 1024.].map(|end| {
                fog.set(
                    &mut scene
                        .app
                        .world_mut()
                        .resource_mut::<Assets<ShaderBuffer>>(),
                    voxel_render::TerrainFog::builder()
                        .border(voxel_render::BorderFog { start: 700., end })
                        .build(),
                );
                scene.colors([(32, 32)])[0].x
            });
        assert!(
            interior < 0.02 && border < 0.02 && clipped > 0.25,
            "last shadow tap at three fog distances: {interior}, {border}, {clipped}"
        );
    }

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
            // Exercise the texture-free palette fallback.
            albedos: &[],
        };
        let window = Window {
            eye: Vec2::new(-1020., 620.),
            reach: 2048.,
        };
        let mut keys: Vec<_> = window.candidates().collect();
        keys.sort_unstable_by(|a, b| a.1.total_cmp(&b.1));
        for pass in ["cold", "warm"] {
            let start = Instant::now();
            let (mut vertices, mut indices, mut bytes) = (0, 0, 0);
            let (mut fine, mut colors, mut layers) = (0, 0, 0);
            for &(key, distance) in &keys {
                let resolution = Window::resolution(distance, None);
                let BuiltTile {
                    mesh,
                    surface,
                    rocks,
                    ..
                } = painter.build(key, resolution).unwrap();
                // Count the two real replacement buffers, not the capacity of the resident arrays.
                fine += usize::from(resolution == DistantResolution::Fine);
                colors += surface.len();
                layers += rocks.len();
                vertices += mesh.count_vertices();
                indices += mesh.indices().unwrap().len();
                bytes += mesh.get_vertex_buffer_size()
                    + mesh.get_index_buffer_bytes().unwrap().len();
            }
            assert_eq!(layers, colors * 2);
            println!(
                "{pass} {} tiles ({fine} fine): {vertices} vertices, {indices} indices, {bytes} mesh bytes, {colors} color bytes, {layers} rock bytes, {} mesh + texture bytes, {:.2} ms",
                keys.len(),
                bytes + colors + layers,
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

    /// Simultaneous completions keep pigments and integer rock data in the same local slot.
    #[test]
    fn completed_tiles_share_the_material_and_preserve_independent_layers() {
        let make = |resolution: DistantResolution, color: u8| {
            let count = resolution.side().pow(2);
            BuiltTile::builder()
                .mesh(Mesh::from(Cuboid::default()))
                .patch(
                    std::iter::repeat_n((0, 0), HeightPatch::SIDE.pow(2))
                        .collect(),
                )
                .surface(vec![color; count * 4])
                .rocks(vec![!color; count * 8])
                .build()
        };
        let mut app =
            window_with_job(Ok(Some(make(DistantResolution::Fine, 37))));
        let left = IVec2::new(2, 0);
        let right = IVec2::new(-2, 0);
        let far = IVec2::new(3, 1);
        for (key, resolution, slot, color) in [
            (right, DistantResolution::Fine, Window::SLOTS - 2, 222),
            (
                far,
                DistantResolution::Coarse,
                Window::COARSE_LAYERS - 1,
                84,
            ),
        ] {
            let job = AsyncComputeTaskPool::get().spawn(async move {
                TaskOutcome {
                    value: Ok(Some(make(resolution, color))),
                    elapsed: Duration::ZERO,
                }
            });
            app.world_mut().resource_mut::<Horizon>().tiles.insert(
                key,
                Tile::Pending {
                    job,
                    previous: None,
                    failures: 0,
                    resolution,
                    slot,
                },
            );
        }
        let mut uploads = 0;
        let start = Instant::now();
        loop {
            app.update();
            // A CPU mirror update alone cannot refresh an already resident GPU image.
            uploads += app
                .world_mut()
                .resource_mut::<Messages<ImageLayer>>()
                .drain()
                .count();
            if app.world().resource::<HorizonCoverage>().pending == 0 {
                break;
            }
            assert!(start.elapsed() < Duration::from_secs(5));
            std::thread::yield_now();
        }
        assert_eq!(uploads, 6);
        let world = app.world();
        let horizon = world.resource::<Horizon>();
        let materials = world.resource::<Assets<HorizonMaterial>>();
        assert_eq!(materials.len(), 1);
        let handle = horizon.material.as_ref().unwrap();
        let atlas = materials.get(handle).unwrap();
        // Check conversion in both directions so sRGB bytes cannot be bound as linear floats.
        for rock in Rock::ALL {
            let linear =
                LinearRgba::from_vec4(atlas.rock_colors[rock as usize]);
            assert_eq!(Srgba::from(linear).to_u8_array()[..3], rock.srgb());
        }
        let images = world.resource::<Assets<Image>>();
        for (key, expected) in [(left, 37_u8), (right, 222), (far, 84)] {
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
            let (surface, rocks) = if key == far {
                (&atlas.coarse, &atlas.coarse_rocks)
            } else {
                (&atlas.fine, &atlas.fine_rocks)
            };
            let layer = tag - Window::slots(tile.resolution).start;
            for (handle, format, bytes, value) in [
                (surface, TextureFormat::Rgba8UnormSrgb, 4, expected),
                (rocks, TextureFormat::Rgba16Uint, 8, !expected),
            ] {
                let image = images.get(handle).unwrap();
                assert_eq!(image.texture_descriptor.format, format);
                let size = bytes * tile.resolution.side().pow(2);
                let pixels = image.data.as_deref().unwrap();
                assert!(
                    pixels[layer * size..(layer + 1) * size]
                        .iter()
                        .all(|&c| c == value)
                );
            }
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

    /// Moving an occluder into view or swapping back a previously extracted handle and editing
    /// it after `AssetEventSystems` must update both the clipped base and GPU mesh on frame 1.
    #[test]
    #[ignore = "requires a graphics adapter for first-frame late-edit readback"]
    fn late_and_reattached_mesh_edits_render_on_first_frame() {
        use bevy::render::mesh::RenderMesh;
        let panel = |w: f32, layer: f32, x: f32| {
            Mesh::from(Rectangle::new(w, w))
                .translated_by(Vec3::new(x, 0., -200.))
                .with_inserted_attribute(
                    Mesh::ATTRIBUTE_COLOR,
                    vec![
                        Vec3::ONE
                            .extend(mesh::TEXTURED_WALL + layer)
                            .to_array();
                        4
                    ],
                )
        };
        let center = |image: Image| {
            image
                .try_into_dynamic()
                .unwrap()
                .into_rgb8()
                .get_pixel(128, 128)
                .0
        };
        // An empty revision and a removal can both erase the previous upload's digest.
        for history in ["attached", "detached", "empty", "reinserted"] {
            let swap = history != "attached";
            for msaa in [Msaa::Off, Msaa::Sample4] {
                for late in [false, true] {
                    let mut scene = HorizonScene::new();
                    let (camera, [_base, mask]) = scene.seam_camera(
                        UVec2::splat(256),
                        0.12,
                        [panel(4., 255., 0.), panel(2., 127., 8.)],
                    );
                    let world = scene.app.world_mut();
                    world.entity_mut(camera).insert(msaa);
                    world.get_mut::<Camera>(camera).unwrap().clear_color =
                        ClearColorConfig::Custom(Color::linear_rgb(1., 0., 1.));
                    let handle = world.get::<Mesh3d>(mask).unwrap().0.clone();
                    let id = handle.id();
                    let (writer, receiver) = std::sync::mpsc::channel::<Mesh>();
                    let receiver = std::sync::Mutex::new(receiver);
                    scene.app.add_systems(
                        PostUpdate,
                        (move |mut meshes: ResMut<'_, Assets<Mesh>>| {
                            if let Ok(edit) =
                                receiver.lock().unwrap().try_recv()
                            {
                                *meshes.get_mut(id).unwrap() = edit;
                            }
                        })
                        .after(bevy::asset::AssetEventSystems)
                        .before(proxies::ProxyBatches::sync),
                    );
                    let _ = center(scene.capture());
                    if swap {
                        let other = scene
                            .app
                            .world_mut()
                            .resource_mut::<Assets<Mesh>>()
                            .add(panel(2., 127., -8.));
                        scene
                            .app
                            .world_mut()
                            .entity_mut(mask)
                            .insert(Mesh3d(other));
                        let _ = center(scene.capture());
                        // Advance the detached GPU copy to X = 6 via several asset histories.
                        if history == "empty" {
                            *scene
                                .app
                                .world_mut()
                                .resource_mut::<Assets<Mesh>>()
                                .get_mut(id)
                                .unwrap() =
                                Mesh::from(mesh::Geometry::default());
                            scene.app.update();
                        }
                        let mut meshes = scene
                            .app
                            .world_mut()
                            .resource_mut::<Assets<Mesh>>();
                        let away = panel(2., 127., 6.);
                        if history == "reinserted" {
                            meshes.remove(id).unwrap();
                            meshes.insert(id, away).unwrap();
                        } else {
                            *meshes.get_mut(id).unwrap() = away;
                        }
                        let _ = center(scene.capture());
                        scene
                            .app
                            .world_mut()
                            .entity_mut(mask)
                            .insert(Mesh3d(handle.clone()));
                    }
                    let edit = panel(2., 127., 0.);
                    if late {
                        writer.send(edit).unwrap();
                    } else {
                        *scene
                            .app
                            .world_mut()
                            .resource_mut::<Assets<Mesh>>()
                            .get_mut(id)
                            .unwrap() = edit;
                    }
                    // Request the screenshot before the single update under test so `gpu_x`
                    // is sampled right after frame 1's extraction rather than after polling.
                    let (tx, rx) = std::sync::mpsc::channel();
                    scene
                        .app
                        .world_mut()
                        .spawn(bevy::render::view::screenshot::Screenshot::image(
                            scene.target.clone(),
                        ))
                        .observe(
                            move |shot: On<
                                '_,
                                '_,
                                bevy::render::view::screenshot::ScreenshotCaptured,
                            >| {
                                tx.send(shot.image.clone()).unwrap();
                            },
                        );
                    scene.app.update();
                    let gpu_x = scene
                        .app
                        .sub_app(bevy::render::RenderApp)
                        .world()
                        .resource::<bevy::render::render_asset::RenderAssets<RenderMesh>>()
                        .get(id)
                        .unwrap()
                        .aabb_center
                        .x;
                    // Bound readback after sampling the first frame's GPU position.
                    let deadline = Instant::now() + Duration::from_secs(60);
                    let first_shot = loop {
                        use std::sync::mpsc::TryRecvError;
                        match rx.try_recv() {
                            Ok(image) => break image,
                            Err(TryRecvError::Disconnected) => {
                                panic!("first-frame readback disconnected")
                            },
                            Err(TryRecvError::Empty) => assert!(
                                Instant::now() < deadline,
                                "first-frame readback timed out"
                            ),
                        }
                        scene.app.update();
                    };
                    let first = center(first_shot);
                    let stable = center(scene.capture());
                    assert_eq!(
                        gpu_x, 0.,
                        "history={history} msaa={msaa:?} late={late}"
                    );
                    assert_eq!(
                        first, stable,
                        "history={history} msaa={msaa:?} late={late}"
                    );
                    assert!(
                        first[0] > first[1] && first[0] > first[2],
                        "history={history} msaa={msaa:?} late={late} first={first:?}"
                    );
                }
            }
        }
    }

    /// A vertical dropped crown at height 1026 must leave zero background pinholes along its cap.
    #[test]
    #[ignore = "requires a graphics adapter for vertical-to-cap seam readback"]
    fn vertical_dropped_crown_cap_seam_has_zero_pinholes() {
        use voxel_block::Face;
        let mut scene = HorizonScene::new();
        let drop = proxies::CROWN_DROP;
        let natural = Vec3::new(-256., 0., -256.);
        let landmark = Vec3::new(-64., 992., -64.);
        let layer = Vec3::Y.extend(mesh::CANOPY);
        let mut shape = mesh::Geometry::default();
        shape.landmark_face(IVec3::ZERO, Face::South, layer);
        shape.landmark_face(IVec3::ZERO, Face::Up, layer);
        let mut crown = Mesh::from(shape);
        let x0 = -63. - natural.x;
        let x1 = -55. - natural.x;
        let z0 = -67. - natural.z;
        let z1 = -59. - natural.z;
        let y0 = 1020. + drop;
        let y1 = 1026. + drop;
        let mut positions = Vec::new();
        for side in [Face::South, Face::Up] {
            let (u, v) = side.basis();
            let n = side.normal().as_vec3();
            for shift in [-u - v, u - v, u + v, -u + v] {
                let p = n + shift;
                positions.push([
                    if p.x < 0. { x0 } else { x1 },
                    if p.y < 0. { y0 } else { y1 },
                    if p.z < 0. { z0 } else { z1 },
                ]);
            }
        }
        crown.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions);
        let mut block = mesh::Geometry::default();
        block.landmark_face(
            IVec3::new(5, 30, 4),
            Face::South,
            Vec3::X.extend(mesh::TEXTURED_WALL + 127.),
        );
        let (camera, [tree, mask]) = scene.seam_camera(
            UVec2::new(640, 480),
            0.00225,
            [crown, Mesh::from(block)],
        );
        for (entity, origin) in [(tree, natural), (mask, landmark)] {
            scene
                .app
                .world_mut()
                .entity_mut(entity)
                .insert(Transform::from_translation(origin));
        }
        for samples in [Msaa::Off, Msaa::Sample4] {
            for step in 0..16 {
                // Step by 1/8192 (one f32 ULP at 1026.0) to probe sub-pixel rasterization
                // right across the shared top edge between the dropped side and its cap.
                let target =
                    Vec3::new(-60.5, 1026. + (step % 8) as f32 / 8192., -59.);
                let eye = target
                    + Vec3::new(((step / 8) as f32 - 0.5) * 8., 120., 160.);
                scene.app.world_mut().entity_mut(camera).insert((
                    samples,
                    Transform::from_translation(eye)
                        .looking_at(target, Vec3::Y),
                ));
                let [blue, pink] = scene
                    .backgrounds(camera)
                    .map(|im| im.try_into_dynamic().unwrap().into_rgb8());
                for y in 80..400 {
                    for x in 100..540 {
                        assert_eq!(
                            blue.get_pixel(x, y),
                            pink.get_pixel(x, y),
                            "{samples:?} step={step} ({x},{y})"
                        );
                    }
                }
            }
        }
    }

    /// A render-only certified landmark already extracted to the GPU must not panic when an
    /// unrelated mesh borrow triggers validation or a new neighbor covers one of its faces.
    #[test]
    #[ignore = "requires a graphics adapter for render-only landmark extraction"]
    fn extracted_render_only_landmark_survives_unrelated_borrow() {
        let mut scene = HorizonScene::new();
        let panel = || {
            Mesh::from(Rectangle::new(1., 1.))
                .translated_by(Vec3::new(8., 0., -200.))
                .with_inserted_attribute(
                    Mesh::ATTRIBUTE_COLOR,
                    vec![
                        Vec3::ONE.extend(mesh::TEXTURED_WALL + 127.).to_array();
                        4
                    ],
                )
        };
        let (_, [wall, extra]) =
            scene.seam_camera(UVec2::splat(256), 0.12, [panel(), panel()]);
        let world = scene.app.world_mut();
        world.entity_mut(extra).insert(Visibility::Hidden);
        let mut cube = mesh::Geometry::default();
        for face in voxel_block::Face::ALL {
            cube.landmark_face(
                IVec3::ZERO,
                face,
                Vec3::ONE.extend(mesh::TEXTURED_WALL + 127.),
            );
        }
        let mut render_only = Mesh::from(cube);
        render_only.asset_usage = bevy::asset::RenderAssetUsages::RENDER_WORLD;
        let (tag, draw) = super::landmarks::LandmarkSlice::store(
            render_only,
            &mut world.resource_mut::<Assets<Mesh>>(),
        );
        let id = draw.id();
        let unrelated = world.resource_mut::<Assets<Mesh>>().add(panel());
        world.entity_mut(wall).insert((
            tag,
            draw,
            Transform::from_xyz(0., 0., -201.),
        ));
        scene.app.update();
        assert!(matches!(
            scene
                .app
                .world()
                .resource::<Assets<Mesh>>()
                .get(id)
                .unwrap()
                .try_indices_option(),
            Err(bevy::mesh::MeshAccessError::ExtractedToRenderWorld)
        ));
        std::hint::black_box(
            scene
                .app
                .world_mut()
                .resource_mut::<Assets<Mesh>>()
                .get_mut(&unrelated)
                .unwrap()
                .count_vertices(),
        );
        scene.app.update();
        let pixel = scene
            .capture()
            .try_into_dynamic()
            .unwrap()
            .into_rgb8()
            .get_pixel(128, 128)
            .0;
        assert!(
            pixel[0] > pixel[1] && pixel[0] > pixel[2],
            "pixel={pixel:?}"
        );
        // A lower texture layer owns exactly one face after the original upload.
        let mut cover = mesh::Geometry::default();
        cover.landmark_face(
            IVec3::ZERO,
            voxel_block::Face::South,
            Vec3::ONE.extend(mesh::TEXTURED_WALL + 105.),
        );
        let world = scene.app.world_mut();
        let peer = world.resource_mut::<Assets<Mesh>>().add(Mesh::from(cover));
        world.entity_mut(extra).insert((
            Mesh3d(peer),
            Transform::from_xyz(0., 0., -201.),
            Visibility::Inherited,
        ));
        scene.app.update();
        let clipped = scene.app.world().get::<Mesh3d>(wall).unwrap().id();
        assert_ne!(clipped, id);
        let gpu = scene
            .app
            .sub_app(RenderApp)
            .world()
            .resource::<RenderAssets<bevy::render::mesh::RenderMesh>>();
        assert!(matches!(
            gpu.get(clipped).unwrap().buffer_info,
            bevy::render::mesh::RenderMeshBufferInfo::Indexed { count: 30, .. }
        ));
        scene.app.world_mut().despawn(extra);
        scene.app.update();
        assert_eq!(scene.app.world().get::<Mesh3d>(wall).unwrap().id(), id);
    }
}
