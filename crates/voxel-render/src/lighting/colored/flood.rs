//! The render world's half of colored light: uploads the occupancy of the chunks entering
//! the volume, and floods the light of its sources two steps further every frame, once for
//! all cameras, before any of them draws, until nothing changed for long enough that the
//! light has settled.

use std::sync::Arc;

use bevy::app::SubApp;
use bevy::prelude::*;
use bevy::render::render_asset::RenderAssets;
use bevy::render::render_resource::binding_types::{
    storage_buffer_read_only_sized, texture_3d, texture_storage_3d,
    uniform_buffer,
};
use bevy::render::render_resource::{
    BindGroup, BindGroupEntries, BindGroupLayoutDescriptor,
    BindGroupLayoutEntries, Buffer, BufferInitDescriptor, BufferUsages,
    CachedComputePipelineId, ComputePassDescriptor, ComputePipelineDescriptor,
    Extent3d, Origin3d, PipelineCache, ShaderStages, ShaderType,
    StorageTextureAccess, TexelCopyBufferLayout, TexelCopyTextureInfo, Texture,
    TextureAspect, TextureDescriptor, TextureDimension, TextureFormat,
    TextureSampleType, TextureUsages, TextureView, TextureViewDescriptor,
    TextureViewId, UniformBuffer,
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

use super::{ColoredLightImage, ColoredLightUploads, ColoredLightVolume};

/// Cells per workgroup edge of the flood.
const WORKGROUP: u32 = 8;
/// Cells per chunk edge.
const CHUNK: u32 = Chunk::SIZE as u32;
/// Frames the flood keeps running after the last change: light that lost its source falls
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
    /// Bind groups of the two steps, once the material image is on the GPU.
    #[builder(default)]
    groups: Option<[BindGroup; 2]>,
    /// The material image view `groups` bind, to rebind when the image changes.
    #[builder(default)]
    bound_image: Option<TextureViewId>,
    /// Whether the next frame's first step forgets the old light.
    clear: bool,
    /// Frames flooded since the occupancy, the window or the palette last changed.
    #[builder(default)]
    settled: u32,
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
        tracing::info!("colored light flood allocated for {} cells", extent);
        Self::builder()
            .extent(extent)
            .occupancy(occupancy)
            .occupancy_view(occupancy_view)
            .between_view(between_view)
            .palette(Self::palette_buffer(device, palette))
            .palette_source(Arc::clone(palette))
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
    /// frame brings, and writes both steps' parameters. Any change wakes a settled flood.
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
        // New textures start with `settled` at zero.
        let mut changed = uploads.reset || !uploads.chunks.is_empty();
        if !Arc::ptr_eq(&gpu.palette_source, &extracted.palette) {
            gpu.palette = Self::palette_buffer(&device, &extracted.palette);
            gpu.palette_source = Arc::clone(&extracted.palette);
            gpu.groups = None;
            changed = true;
        }
        gpu.clear |= uploads.reset;
        for (chunk, cells) in &uploads.chunks {
            gpu.upload(&queue, *chunk, cells);
        }
        let (window_min, window_size) = extracted.window;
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
                changed = true;
            }
        }
        if changed {
            gpu.settled = 0;
        }
        if let Some(gpu) = created {
            commands.insert_resource(gpu);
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

    /// Floods the light two steps, from the image into the in-between texture and back, so
    /// the image holds the result; the first step forgets the old light after a reset. A
    /// flood that settled rests until something changes.
    fn flood(
        gpu: Option<ResMut<'_, Self>>,
        extracted: Option<Res<'_, ExtractedLightVolume>>,
        flood: Res<'_, ColoredLightFlood>,
        cache: Res<'_, PipelineCache>,
        mut ctx: RenderContext<'_, '_>,
    ) {
        let (Some(mut gpu), Some(extracted)) = (gpu, extracted) else {
            return;
        };
        if gpu.settled >= SETTLE_FRAMES {
            return;
        }
        let (Some(groups), Some(pipeline)) = (
            gpu.groups.as_ref(),
            cache.get_compute_pipeline(flood.pipeline),
        ) else {
            return;
        };
        let workgroups = (extracted.window.1 + (WORKGROUP - 1)) / WORKGROUP;
        {
            let mut pass = ctx.command_encoder().begin_compute_pass(
                &ComputePassDescriptor {
                    label: Some("colored light flood"),
                    timestamp_writes: None,
                },
            );
            pass.set_pipeline(pipeline);
            for group in groups {
                pass.set_bind_group(0, group, &[]);
                pass.dispatch_workgroups(
                    workgroups.x,
                    workgroups.y,
                    workgroups.z,
                );
            }
        }
        gpu.clear = false;
        gpu.settled += 1;
    }
}
