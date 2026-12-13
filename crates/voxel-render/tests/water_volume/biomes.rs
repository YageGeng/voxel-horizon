//! Read back the allocated one-byte ID window to exercise partial texture transfers.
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
        size: u64::from(size.width * size.height),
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
                bytes_per_row: Some(size.width),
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

/// Clear one column without disturbing its wrapped neighbor.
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
        BiomeMap::SIZE as usize * BiomeMap::SIZE as usize
    );
    assert!(blank.iter().all(|&value| value == 0));
    let tile = Arc::new(BiomeTile {
        cells: [Biome::Taiga; BiomeTile::CELLS],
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
            gpu.iter()
                .filter(|&&byte| byte == Biome::Taiga as u8 + 1)
                .count(),
            remaining * BiomeTile::CELLS
        );
    }
}

/// A single large quad spans two biomes at x=0. Neighboring pixels must switch
/// directly from one swatch to the other without a coordinate gradient.
#[test]
#[ignore = "requires an offscreen graphics adapter with texture readback"]
fn merged_faces_switch_biomes_without_interpolating_colors() {
    use super::{PLAIN, View, light, tiled_rectangle};
    use voxel_mesh::PackedVertex;
    use voxel_render::VoxelMaterials;
    let mut scene = Scene::new(&[View::Dry], UVec2::splat(View::SIZE));
    let camera = scene.views[0].1;
    scene.clear_fixture();
    let world = scene.app.world_mut();
    let map = world.resource::<BiomeMap>().clone();
    let mut window = BiomeWindow::default();
    let left = Arc::new(BiomeTile {
        cells: [Biome::Badlands; BiomeTile::CELLS],
    });
    let right = Arc::new(BiomeTile {
        cells: [Biome::Meadow; BiomeTile::CELLS],
    });
    {
        let mut images = world.resource_mut::<Assets<Image>>();
        map.set_palette(&mut images, |biome| {
            let grass = if biome == Biome::Badlands {
                [224, 32, 16]
            } else {
                [16, 224, 32]
            };
            Some([grass, [0, 0, 255], [0, 0, 255]])
        });
        window.follow(
            IVec2::ZERO,
            &BiomeChanges::default(),
            &map,
            &mut images,
            |p| match p.to_array() {
                [-1, -1] => Some(&left),
                [0, -1] => Some(&right),
                // Reverse the pair immediately behind the wall so a wrong side is visible.
                [-1, 0] => Some(&right),
                [0, 0] => Some(&left),
                _ => None,
            },
        );
    }
    world.insert_resource(window);
    let material = world.resource::<VoxelMaterials>().solid.clone();
    let vertex = PackedVertex::builder()
        .layer(PLAIN)
        .light(light(0))
        .paint(2)
        .build();
    let mesh = world.resource_mut::<Assets<Mesh>>().add(tiled_rectangle(
        4.,
        4.,
        Vec2::splat(4.),
        vertex,
    ));
    let face = world
        .spawn((
            Mesh3d(mesh),
            MeshMaterial3d(material),
            Transform::from_xyz(0., 0., -3.5),
        ))
        .id();
    scene.readback("biome boundary", |_, image| {
        let color = |x| {
            image
                .get_color_at(x, View::CENTER)
                .unwrap()
                .to_linear()
                .to_vec3()
        };
        let a = color(View::CENTER - 1);
        let b = color(View::CENTER + 1);
        assert!(a.x > 4. * a.y && b.y > 4. * b.x, "boundary {a:?} to {b:?}");
        assert!(
            a.abs_diff_eq(color(7), 0.02) && b.abs_diff_eq(color(57), 0.02)
        );
    });
    // Preserve the same wrap seam far beyond the precision of a 0.001 offset.
    for z in [0., 33792., 65536., 131072., -65536.] {
        let world = scene.app.world_mut();
        world.get_mut::<Transform>(camera).unwrap().translation.z = z + 3.5;
        world.get_mut::<Transform>(face).unwrap().translation.z = z;
        let color = scene.pixel("distant wall", View::CENTER - 1, View::CENTER);
        assert!(color.x > 4. * color.y, "wrong biome at z={z}: {color:?}");
    }
}
