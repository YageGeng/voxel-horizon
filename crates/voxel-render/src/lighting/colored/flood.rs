//! The render world's half of colored light: uploads the occupancy of the chunks entering
//! the volume, and floods the light of its sources two steps further every frame, once for
//! all cameras, before any of them draws. Only chunks near a recent upload flood, until their
//! light has settled; the rest of the volume keeps the light it has.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use bevy::app::SubApp;
use bevy::prelude::*;
use bevy::render::diagnostic::RecordDiagnostics;
use bevy::render::render_asset::RenderAssets;
use bevy::render::render_resource::binding_types::{
    storage_buffer_read_only_sized, texture_3d, texture_storage_3d,
    uniform_buffer,
};
use bevy::render::render_resource::{
    BindGroup, BindGroupEntries, BindGroupLayoutDescriptor,
    BindGroupLayoutEntries, Buffer, BufferDescriptor, BufferInitDescriptor,
    BufferUsages, CachedComputePipelineId, ComputePassDescriptor,
    ComputePipelineDescriptor, Extent3d, Origin3d, PipelineCache, ShaderStages,
    ShaderType, StorageTextureAccess, TexelCopyBufferLayout,
    TexelCopyTextureInfo, Texture, TextureAspect, TextureDescriptor,
    TextureDimension, TextureFormat, TextureSampleType, TextureUsages,
    TextureView, TextureViewDescriptor, TextureViewId, UniformBuffer,
};
use bevy::render::renderer::{
    RenderContext, RenderDevice, RenderGraph, RenderGraphSystems, RenderQueue,
};
use bevy::render::texture::GpuImage;
use bevy::render::{
    Extract, ExtractSchedule, Render, RenderStartup, RenderSystems,
};
use typed_builder::TypedBuilder;
use voxel_chunk::Chunk;

use super::{
    ColoredLightImage, ColoredLightUploads, ColoredLightVolume, LightCodes,
};

/// Cells per workgroup edge of the flood.
const WORKGROUP: u32 = 8;
/// Cells per chunk edge.
const CHUNK: u32 = Chunk::SIZE as u32;
/// Frames a chunk keeps flooding after a change near it: light that lost its source falls
/// below the faintest color within about 60, and new light has spread as far as it shows.
const SETTLE_FRAMES: u32 = 90;

/// What the render world floods this frame, extracted while colored light is on.
#[derive(Clone, Debug, Resource, TypedBuilder)]
pub(crate) struct ExtractedLightVolume {
    /// The flooded light image the voxel materials sample.
    image: Handle<Image>,
    /// Cells of the volume in texture axes: world x, z, y.
    extent: UVec3,
    /// The window's lowest cell and its size, in texture axes.
    window: (IVec3, UVec3),
    /// Light source values by source code minus 2.
    palette: Arc<[Vec4]>,
}

/// A dispatch's view of the volume, as `colored_light_flood.wesl` declares it.
#[derive(Clone, Copy, Default, PartialEq, ShaderType, TypedBuilder)]
pub(crate) struct FloodParams {
    /// The window's lowest cell, in texture axes.
    window_min: IVec3,
    /// Whether this step forgets the light it reads, keeping only the sources.
    clear: u32,
    /// The window's size in cells, in texture axes.
    window_size: UVec3,
    /// Cells of the volume, in texture axes.
    extent: UVec3,
}

/// The flood's textures and buffers, alive while colored light is on.
#[derive(Resource, TypedBuilder)]
pub(crate) struct ColoredLightGpu {
    /// Cells of the volume, in texture axes.
    extent: UVec3,
    /// Occupancy codes, one byte per cell.
    occupancy: Texture,
    /// View of `occupancy`.
    occupancy_view: TextureView,
    /// The light between the two steps of a frame; the material image holds the result.
    /// The view keeps its texture alive.
    between_view: TextureView,
    /// The light source values.
    palette: Buffer,
    /// The palette `palette` holds, to notice a new one.
    palette_source: Arc<[Vec4]>,
    /// Parameters of the first and the second step of a frame.
    #[builder(default)]
    params: [UniformBuffer<FloodParams>; 2],
    /// The lowest cells of this frame's flooding chunks, relative to the window, in texture
    /// axes.
    chunks: Buffer,
    /// Bind groups of the two steps, once the material image is on the GPU.
    #[builder(default)]
    groups: Option<[BindGroup; 2]>,
    /// The material image view `groups` bind, to rebind when the image changes.
    #[builder(default)]
    bound_image: Option<TextureViewId>,
    /// Whether the next frame's first step forgets the old light.
    clear: bool,
    /// The chunks that still flood.
    #[builder(default)]
    active: FloodingChunks,
    /// Where light can be, so uploads far from every emitter skip the flood.
    lit: LitSlots,
    /// How many chunks `chunks` lists this frame.
    #[builder(default)]
    dispatched: u32,
}

/// Chunks still flooding, by world chunk position, with the frames each has left.
///
/// Light fades by more than half per cell, so a change reaches about 30 cells, less than a
/// chunk: the chunks around a change are the only ones whose light it alters. Light past the
/// window's other chunks stays as it was, which is the light they settled to.
#[derive(Debug, Default)]
pub(crate) struct FloodingChunks(HashMap<IVec3, u32>);

impl FloodingChunks {
    /// Wakes `chunk` and its 26 neighbors for [`SETTLE_FRAMES`].
    fn wake(&mut self, chunk: IVec3) {
        for z in -1..=1 {
            for y in -1..=1 {
                for x in -1..=1 {
                    let frames =
                        self.0.entry(chunk + IVec3::new(x, y, z)).or_default();
                    *frames = SETTLE_FRAMES;
                }
            }
        }
    }

    /// Stops the chunks outside the window `(min, size)` (texture axes) and returns the
    /// lowest cells of the rest, relative to the window.
    fn within(&mut self, (min, size): (IVec3, UVec3)) -> Vec<IVec4> {
        let max = min + size.as_ivec3();
        let mut cells = Vec::with_capacity(self.0.len());
        self.0.retain(|chunk, _| {
            let lowest = (*chunk * Chunk::SIZE).xzy();
            let inside = lowest.cmpge(min).all() && lowest.cmplt(max).all();
            if inside {
                cells.push((lowest - min).extend(0));
            }
            inside
        });
        cells
    }

    /// Counts a flooded frame against every chunk; those out of frames stop.
    fn tick(&mut self) {
        self.0.retain(|_, frames| {
            *frames -= 1;
            *frames > 0
        });
    }
}

/// Which slots of the wrapping volume may hold light, and which hold an emitter.
///
/// Light reaches less than a chunk, so a chunk whose 3³ neighborhood has no emitter settles
/// to darkness. Flooding it is wasted work unless its slot still holds light from an earlier
/// occupant or from before the image was made; such a slot floods once and is clean after.
#[derive(Debug)]
pub(crate) struct LitSlots {
    /// Chunks of the volume along world x, y and z.
    slots: IVec3,
    /// The chunk occupying each slot whose occupancy holds a light source, by slot.
    sources: HashMap<IVec3, IVec3>,
    /// Slots whose light may not be dark.
    lit: HashSet<IVec3>,
}

impl LitSlots {
    /// A volume of `extent` cells (texture axes) whose every slot may hold stale light.
    fn new(extent: UVec3) -> Self {
        let mut this = Self {
            slots: (extent.xzy() / CHUNK).as_ivec3().max(IVec3::ONE),
            sources: HashMap::new(),
            lit: HashSet::new(),
        };
        this.reset();
        this
    }

    /// Forgets every emitter and marks every slot as possibly lit, as after a jump.
    fn reset(&mut self) {
        self.sources.clear();
        let s = self.slots;
        self.lit = (0..s.y)
            .flat_map(|y| {
                (0..s.z).flat_map(move |z| {
                    (0..s.x).map(move |x| IVec3::new(x, y, z))
                })
            })
            .collect();
    }

    /// The volume slot world chunk `chunk` wraps to.
    fn slot(&self, chunk: IVec3) -> IVec3 {
        chunk.rem_euclid(self.slots)
    }

    /// Whether `chunk` is in the volume and its occupancy holds an emitter.
    fn has_source(&self, chunk: IVec3) -> bool {
        self.sources.get(&self.slot(chunk)) == Some(&chunk)
    }

    /// Records the upload of `chunk` with occupancy `cells` and returns whether its
    /// neighborhood must flood: an emitter near it now or before, or stale light in its slot.
    fn track(&mut self, chunk: IVec3, cells: &[u8]) -> bool {
        let slot = self.slot(chunk);
        let had = self.has_source(chunk);
        if cells.iter().any(|&code| code >= LightCodes::FIRST_SOURCE) {
            self.sources.insert(slot, chunk);
        } else {
            // An emitter of the slot's previous occupant left with it.
            self.sources.remove(&slot);
        }
        let near = (-1..=1).any(|z| {
            (-1..=1).any(|y| {
                (-1..=1).any(|x| self.has_source(chunk + IVec3::new(x, y, z)))
            })
        });
        // Flooding clears the slot's stale light, so it counts as clean afterwards.
        let stale = self.lit.remove(&slot);
        if near || had {
            // Light, or its fading remains, may reach every neighbor.
            for z in -1..=1 {
                for y in -1..=1 {
                    for x in -1..=1 {
                        let neighbor = self.slot(chunk + IVec3::new(x, y, z));
                        self.lit.insert(neighbor);
                    }
                }
            }
        }
        near || had || stale
    }
}

/// The flood's compute pipeline and its bind group layout.
#[derive(Resource)]
pub(crate) struct ColoredLightFlood {
    /// Occupancy, the light read, the light written, the palette and the step's parameters.
    layout: BindGroupLayoutDescriptor,
    /// The flood step.
    pipeline: CachedComputePipelineId,
}

impl ColoredLightFlood {
    /// Entry shader of the flood step.
    const SHADER: &str = "shaders/colored_light_flood.wesl";

    /// Registers extraction, the upload and bind group preparation, and the flood, which runs
    /// once per frame at the start of the render graph, before every camera.
    pub(crate) fn register(render: &mut SubApp) {
        render
            .add_systems(RenderStartup, Self::initialize)
            .add_systems(ExtractSchedule, ExtractedLightVolume::extract)
            .add_systems(
                Render,
                (
                    ColoredLightGpu::prepare
                        .in_set(RenderSystems::PrepareResources),
                    ColoredLightGpu::bind
                        .in_set(RenderSystems::PrepareBindGroups),
                ),
            )
            .add_systems(
                RenderGraph,
                ColoredLightGpu::flood.in_set(RenderGraphSystems::Begin),
            );
    }

    /// Loads the shader and queues the pipeline.
    fn initialize(
        mut commands: Commands<'_, '_>,
        assets: Res<'_, AssetServer>,
        cache: Res<'_, PipelineCache>,
    ) {
        let layout = BindGroupLayoutDescriptor::new(
            "colored light flood",
            &BindGroupLayoutEntries::sequential(
                ShaderStages::COMPUTE,
                (
                    texture_3d(TextureSampleType::Uint),
                    texture_3d(TextureSampleType::Float { filterable: false }),
                    texture_storage_3d(
                        ColoredLightImage::FORMAT,
                        StorageTextureAccess::WriteOnly,
                    ),
                    storage_buffer_read_only_sized(false, None),
                    uniform_buffer::<FloodParams>(false),
                    storage_buffer_read_only_sized(false, None),
                ),
            ),
        );
        let pipeline =
            cache.queue_compute_pipeline(ComputePipelineDescriptor {
                label: Some("colored light flood".into()),
                layout: vec![layout.clone()],
                shader: assets.load(Self::SHADER),
                ..default()
            });
        commands.insert_resource(Self { layout, pipeline });
    }
}

impl ExtractedLightVolume {
    /// Extracts the placed volume with its image, or removes last frame's once colored light
    /// is off, which drops the flood's textures with it.
    fn extract(
        mut commands: Commands<'_, '_>,
        volume: Extract<'_, '_, Option<Res<'_, ColoredLightVolume>>>,
        image: Extract<'_, '_, Option<Res<'_, ColoredLightImage>>>,
    ) {
        let extracted = volume.as_ref().and_then(|volume| {
            let image = image.as_ref()?.image.clone()?;
            let (min, size) = volume.window_cells()?;
            let extent = volume.extent();
            Some(
                Self::builder()
                    .image(image)
                    .extent(UVec3::new(extent.x, extent.z, extent.y))
                    .window((min.xzy(), size.xzy().as_uvec3()))
                    .palette(Arc::clone(volume.codes().palette()))
                    .build(),
            )
        });
        match extracted {
            Some(extracted) => commands.insert_resource(extracted),
            None => commands.remove_resource::<Self>(),
        }
    }
}

impl ColoredLightGpu {
    /// The flood's textures and buffers for a volume of `extent` cells (texture axes).
    fn new(
        device: &RenderDevice,
        extent: UVec3,
        palette: &Arc<[Vec4]>,
    ) -> Self {
        let texture = |label, format, usage| {
            let texture = device.create_texture(&TextureDescriptor {
                label: Some(label),
                size: Extent3d {
                    width: extent.x,
                    height: extent.y,
                    depth_or_array_layers: extent.z,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: TextureDimension::D3,
                format,
                usage,
                view_formats: &[],
            });
            let view = texture.create_view(&TextureViewDescriptor::default());
            (texture, view)
        };
        let (occupancy, occupancy_view) = texture(
            "colored light occupancy",
            TextureFormat::R8Uint,
            TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
        );
        let (_, between_view) = texture(
            "colored light flood",
            ColoredLightImage::FORMAT,
            TextureUsages::TEXTURE_BINDING | TextureUsages::STORAGE_BINDING,
        );
        // One entry per chunk of the volume, the most a window can flood.
        let capacity = (extent / CHUNK).element_product();
        let chunks = device.create_buffer(&BufferDescriptor {
            label: Some("colored light flooding chunks"),
            size: u64::from(capacity) * size_of::<IVec4>() as u64,
            usage: BufferUsages::STORAGE | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        tracing::info!("colored light flood allocated for {} cells", extent);
        Self::builder()
            .extent(extent)
            .occupancy(occupancy)
            .occupancy_view(occupancy_view)
            .between_view(between_view)
            .palette(Self::palette_buffer(device, palette))
            .palette_source(Arc::clone(palette))
            .chunks(chunks)
            .lit(LitSlots::new(extent))
            // Both light textures start zeroed, but the image may come from an earlier volume.
            .clear(true)
            .build()
    }

    /// A storage buffer of the `palette`, with one entry when it is empty, as a binding
    /// cannot be.
    fn palette_buffer(device: &RenderDevice, palette: &[Vec4]) -> Buffer {
        let entries: Vec<Vec4> = if palette.is_empty() {
            vec![Vec4::ZERO]
        } else {
            palette.to_vec()
        };
        let bytes: Vec<u8> = entries
            .iter()
            .flat_map(|entry| entry.to_array())
            .flat_map(f32::to_le_bytes)
            .collect();
        device.create_buffer_with_data(&BufferInitDescriptor {
            label: Some("colored light palette"),
            contents: &bytes,
            usage: BufferUsages::STORAGE,
        })
    }

    /// Follows the extracted volume: makes or drops the textures, uploads the chunks this
    /// frame brings, writes both steps' parameters and lists the chunks that flood. An upload
    /// wakes the chunks around it; a new palette wakes the whole window.
    fn prepare(
        mut commands: Commands<'_, '_>,
        extracted: Option<Res<'_, ExtractedLightVolume>>,
        uploads: Res<'_, ColoredLightUploads>,
        gpu: Option<ResMut<'_, Self>>,
        device: Res<'_, RenderDevice>,
        queue: Res<'_, RenderQueue>,
    ) {
        let Some(extracted) = extracted else {
            if gpu.is_some() {
                commands.remove_resource::<Self>();
                tracing::info!("colored light flood released");
            }
            return;
        };
        // A volume of a new extent gets new textures, which take this frame's chunks too.
        let mut created = None;
        let gpu: &mut Self = match gpu {
            Some(gpu) if gpu.extent == extracted.extent => gpu.into_inner(),
            _ => created.insert(Self::new(
                &device,
                extracted.extent,
                &extracted.palette,
            )),
        };
        let (window_min, window_size) = extracted.window;
        if !Arc::ptr_eq(&gpu.palette_source, &extracted.palette) {
            gpu.palette = Self::palette_buffer(&device, &extracted.palette);
            gpu.palette_source = Arc::clone(&extracted.palette);
            gpu.groups = None;
            gpu.wake_window(extracted.window);
        }
        gpu.clear |= uploads.reset;
        if uploads.reset {
            gpu.lit.reset();
        }
        for (chunk, cells) in &uploads.chunks {
            gpu.upload(&queue, *chunk, cells);
            // Chunks far from every emitter stay dark; only nearby light needs a flood.
            if gpu.lit.track(*chunk, cells) {
                gpu.active.wake(*chunk);
            }
        }
        let clear = gpu.clear;
        for (step, params) in gpu.params.iter_mut().enumerate() {
            let wanted = FloodParams::builder()
                .window_min(window_min)
                // Only the first step forgets the old light.
                .clear(u32::from(step == 0 && clear))
                .window_size(window_size)
                .extent(extracted.extent)
                .build();
            if *params.get() != wanted || params.buffer().is_none() {
                params.set(wanted);
                params.write_buffer(&device, &queue);
            }
        }
        let chunks = gpu.active.within(extracted.window);
        gpu.dispatched = u32::try_from(chunks.len()).unwrap_or(u32::MAX);
        if !chunks.is_empty() {
            let bytes: Vec<u8> = chunks
                .iter()
                .flat_map(|cell| cell.to_array())
                .flat_map(i32::to_le_bytes)
                .collect();
            queue.write_buffer(&gpu.chunks, 0, &bytes);
        }
        if let Some(gpu) = created {
            commands.insert_resource(gpu);
        }
    }

    /// Wakes every chunk of the window `(min, size)` (texture axes).
    fn wake_window(&mut self, (min, size): (IVec3, UVec3)) {
        let lowest = min.xzy() / Chunk::SIZE;
        let count = size.xzy().as_ivec3() / Chunk::SIZE;
        for y in 0..count.y {
            for z in 0..count.z {
                for x in 0..count.x {
                    self.active.wake(lowest + IVec3::new(x, y, z));
                }
            }
        }
    }

    /// Writes the occupancy `cells` of `chunk` (chunk storage order x, z, y, which is the
    /// texture's x, y, z) where the volume's wrapping puts it.
    fn upload(&self, queue: &RenderQueue, chunk: IVec3, cells: &[u8]) {
        let origin = (chunk.xzy() * Chunk::SIZE)
            .rem_euclid(self.extent.as_ivec3())
            .as_uvec3();
        queue.write_texture(
            TexelCopyTextureInfo {
                texture: &self.occupancy,
                mip_level: 0,
                origin: Origin3d {
                    x: origin.x,
                    y: origin.y,
                    z: origin.z,
                },
                aspect: TextureAspect::All,
            },
            cells,
            TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(CHUNK),
                rows_per_image: Some(CHUNK),
            },
            Extent3d {
                width: CHUNK,
                height: CHUNK,
                depth_or_array_layers: CHUNK,
            },
        );
    }

    /// Binds both steps once the material image is on the GPU: the first reads the image and
    /// writes the in-between texture, the second the other way round. The groups stay until
    /// the image, the palette or the textures change.
    fn bind(
        gpu: Option<ResMut<'_, Self>>,
        extracted: Option<Res<'_, ExtractedLightVolume>>,
        flood: Res<'_, ColoredLightFlood>,
        cache: Res<'_, PipelineCache>,
        images: Res<'_, RenderAssets<GpuImage>>,
        device: Res<'_, RenderDevice>,
    ) {
        let (Some(mut gpu), Some(extracted)) = (gpu, extracted) else {
            return;
        };
        let Some(image) = images.get(&extracted.image) else {
            gpu.groups = None;
            return;
        };
        let view = image.texture_view.id();
        if gpu.groups.is_some() && gpu.bound_image == Some(view) {
            return;
        }
        let (Some(first), Some(second)) =
            (gpu.params[0].binding(), gpu.params[1].binding())
        else {
            return;
        };
        let layout = cache.get_bind_group_layout(&flood.layout);
        let group = |read: &TextureView, write: &TextureView, params| {
            device.create_bind_group(
                "colored light flood",
                &layout,
                &BindGroupEntries::sequential((
                    &gpu.occupancy_view,
                    read,
                    write,
                    gpu.palette.as_entire_binding(),
                    params,
                    gpu.chunks.as_entire_binding(),
                )),
            )
        };
        let groups = [
            group(&image.texture_view, &gpu.between_view, first),
            group(&gpu.between_view, &image.texture_view, second),
        ];
        gpu.groups = Some(groups);
        gpu.bound_image = Some(view);
    }

    /// Floods the listed chunks' light two steps, from the image into the in-between texture
    /// and back, so the image holds the result; the first step forgets the old light after a
    /// reset, which wakes the whole window. Nothing runs while every chunk has settled.
    fn flood(
        gpu: Option<ResMut<'_, Self>>,
        flood: Res<'_, ColoredLightFlood>,
        cache: Res<'_, PipelineCache>,
        mut ctx: RenderContext<'_, '_>,
    ) {
        let Some(mut gpu) = gpu else {
            return;
        };
        if gpu.dispatched == 0 {
            return;
        }
        let (Some(groups), Some(pipeline)) = (
            gpu.groups.as_ref(),
            cache.get_compute_pipeline(flood.pipeline),
        ) else {
            return;
        };
        // Each chunk is a stack of workgroups along z.
        let per_chunk = CHUNK / WORKGROUP;
        let recorder = ctx.diagnostic_recorder();
        let diagnostics = recorder.as_deref();
        let mut pass =
            ctx.command_encoder()
                .begin_compute_pass(&ComputePassDescriptor {
                    label: Some("colored light flood"),
                    timestamp_writes: None,
                });
        let span = diagnostics.pass_span(&mut pass, "colored light flood");
        pass.set_pipeline(pipeline);
        for group in groups {
            pass.set_bind_group(0, group, &[]);
            pass.dispatch_workgroups(
                per_chunk,
                per_chunk,
                per_chunk * gpu.dispatched,
            );
        }
        span.end(&mut pass);
        gpu.clear = false;
        // Only a frame that flooded counts, so chunks woken while the pipeline still compiles
        // keep their frames.
        gpu.active.tick();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A window of 4 × 2 × 4 chunks (world x, y, z) from chunk (-2, 0, -2), in texture axes.
    const WINDOW: (IVec3, UVec3) =
        (IVec3::new(-64, -64, 0), UVec3::new(128, 128, 64));

    /// An upload wakes its chunk and the neighbors inside the window, for exactly
    /// [`SETTLE_FRAMES`] frames, each listed by its lowest cell relative to the window.
    #[test]
    fn uploads_wake_their_neighborhood_until_settled() {
        let mut chunks = FloodingChunks::default();
        chunks.wake(IVec3::new(-2, 0, -2));
        let first = chunks.within(WINDOW);
        // Only the 2 × 2 × 2 corner of the 3³ neighborhood lies inside the window.
        assert_eq!(first.len(), 8);
        assert!(first.contains(&IVec4::ZERO));
        assert!(first.contains(&IVec4::new(32, 32, 32, 0)));
        for _ in 0..SETTLE_FRAMES {
            assert_eq!(chunks.within(WINDOW).len(), 8);
            chunks.tick();
        }
        assert!(chunks.within(WINDOW).is_empty());
    }

    /// A fresh volume floods each slot once to clear stale light, and afterwards only around
    /// emitters, including the upload that removes one.
    #[test]
    fn only_uploads_near_light_flood() {
        let dark = vec![0u8; (CHUNK * CHUNK * CHUNK) as usize];
        let mut lamp = dark.clone();
        lamp[0] = LightCodes::FIRST_SOURCE;
        // 4 × 2 × 4 chunks along world x, y, z, in texture axes.
        let mut slots = LitSlots::new(UVec3::new(128, 128, 64));
        assert!(slots.track(IVec3::ZERO, &dark));
        assert!(!slots.track(IVec3::ZERO, &dark));
        // The same slot one lap away is clean too.
        assert!(!slots.track(IVec3::new(4, 0, 0), &dark));
        assert!(slots.track(IVec3::ZERO, &lamp));
        // A neighbor of the emitter floods even when it has no light of its own.
        assert!(slots.track(IVec3::new(1, 1, 1), &dark));
        assert!(slots.track(IVec3::new(1, 1, 1), &dark));
        // Removing the emitter floods to fade its light; its neighbor's slot stays marked.
        assert!(slots.track(IVec3::ZERO, &dark));
        assert!(slots.track(IVec3::new(1, 1, 1), &dark));
        assert!(!slots.track(IVec3::new(1, 1, 1), &dark));
        // A jump makes every slot stale again.
        slots.reset();
        assert!(slots.track(IVec3::new(2, 0, 2), &dark));
    }

    /// Waking a chunk again restarts its frames, and frames that did not flood do not count.
    #[test]
    fn only_flooded_frames_count() {
        let mut chunks = FloodingChunks::default();
        chunks.wake(IVec3::ZERO);
        // Frames before the pipeline is ready list the chunks without ticking.
        for _ in 0..2 * SETTLE_FRAMES {
            assert!(!chunks.within(WINDOW).is_empty());
        }
        for _ in 0..SETTLE_FRAMES - 1 {
            chunks.tick();
        }
        chunks.wake(IVec3::ZERO);
        for _ in 0..SETTLE_FRAMES {
            assert!(!chunks.within(WINDOW).is_empty());
            chunks.tick();
        }
        assert!(chunks.within(WINDOW).is_empty());
    }
}
