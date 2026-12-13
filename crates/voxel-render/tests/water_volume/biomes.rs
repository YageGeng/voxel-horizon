//! Read back an already allocated three-layer atlas to exercise partial texture transfers.
use super::Scene;
use bevy::{
    prelude::*,
    render::{
        RenderApp,
        render_asset::RenderAssets,
        render_resource::{
            BufferDescriptor, BufferUsages, MapMode, PollType,
            TexelCopyBufferInfo, TexelCopyBufferLayout, TextureUsages,
        },
        renderer::{RenderDevice, RenderQueue},
        texture::GpuImage,
    },
};
use std::sync::{Arc, mpsc};
use voxel_chunk::{Biome, BiomeChanges, BiomeTile};
use voxel_render::{BiomeMap, BiomeWindow};

/// Submit a copy on the production render queue and wait explicitly in this windowless test.
fn read(app: &App, handle: &Handle<Image>) -> Vec<u8> {
    let world = app.sub_app(RenderApp).world();
    let device = world.resource::<RenderDevice>();
    let queue = world.resource::<RenderQueue>();
    let gpu = world
        .resource::<RenderAssets<GpuImage>>()
        .get(handle)
        .expect("allocated biome image");
    let size = gpu.texture_descriptor.size;
    let buffer = device.create_buffer(&BufferDescriptor {
        label: Some("biome verification"),
        size: u64::from(
            size.width * size.height * size.depth_or_array_layers * 4,
        ),
        mapped_at_creation: false,
        usage: BufferUsages::MAP_READ | BufferUsages::COPY_DST,
    });
    let mut encoder = device.create_command_encoder(&default());
    encoder.copy_texture_to_buffer(
        gpu.texture.as_image_copy(),
        TexelCopyBufferInfo {
            buffer: &buffer,
            layout: TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(size.width * 4),
                rows_per_image: Some(size.height),
            },
        },
        size,
    );
    queue.submit([encoder.finish()]);
    let (send, recv) = mpsc::channel();
    let slice = buffer.slice(..);
    slice.map_async(MapMode::Read, move |result| {
        send.send(result).expect("readback channel")
    });
    device
        .poll(PollType::wait_indefinitely())
        .expect("GPU completion");
    recv.recv().expect("map callback").expect("mapped readback");
    let bytes = slice
        .get_mapped_range()
        .expect("mapped pixel data")
        .to_vec();
    buffer.unmap();
    bytes
}

/// Compare all layers, including clearing one column without disturbing its wrapped neighbor.
#[test]
#[ignore = "requires an offscreen graphics adapter with texture readback"]
fn biome_patch_round_trip() {
    let mut app = Scene::new(&[], UVec2::splat(64)).app;
    let map = app.world().resource::<BiomeMap>().clone();
    app.world_mut()
        .resource_mut::<Assets<Image>>()
        .get_mut(&map.image)
        .expect("atlas")
        .texture_descriptor
        .usage |= TextureUsages::COPY_SRC;
    app.init_resource::<BiomeWindow>();
    app.update();
    let blank = read(&app, &map.image);
    assert_eq!(
        blank.len(),
        BiomeMap::SIZE as usize * BiomeMap::SIZE as usize * 3 * 4
    );
    assert!(blank.iter().all(|&value| value == 0));
    let tile = Arc::new(BiomeTile {
        cells: [Biome::Taiga; BiomeTile::CELLS],
        colors: Some(std::array::from_fn(|i| {
            [[i as u8, 2, 3], [4, 5, i as u8], [90, i as u8, 204]]
        })),
    });
    let mut changes = BiomeChanges::default();
    for remaining in [2, 1, 0] {
        changes.record(if remaining == 1 {
            -IVec2::ONE
        } else {
            IVec2::ZERO
        });
        let count = app.world_mut().resource_scope(
            |world, mut window: Mut<'_, BiomeWindow>| {
                window.follow(
                    IVec2::ZERO,
                    &changes,
                    &map,
                    &mut world.resource_mut::<Assets<Image>>(),
                    |key| {
                        ((remaining > 0 && key == IVec2::ZERO)
                            || (remaining == 2 && key == -IVec2::ONE))
                            .then_some(&tile)
                    },
                )
            },
        );
        assert_eq!(count, if remaining == 2 { 2 } else { 1 });
        app.update();
        let gpu = read(&app, &map.image);
        let cpu = app
            .world()
            .resource::<Assets<Image>>()
            .get(&map.image)
            .expect("atlas")
            .data
            .as_ref()
            .expect("CPU mirror");
        assert_eq!(
            gpu.iter().zip(cpu).position(|(a, b)| a != b),
            None,
            "wrong texel with {remaining} tiles"
        );
        assert_eq!(gpu.len(), cpu.len());
        assert_eq!(
            gpu.iter().filter(|&&byte| byte == 255).count(),
            remaining * BiomeTile::SAMPLES * 3
        );
    }
}
