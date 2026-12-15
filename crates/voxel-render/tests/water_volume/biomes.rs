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

/// A marked wall joins two neighbouring columns linearly, including at x=0.
/// A shared item samples its owner's row and ignores the fragment's world column.
#[test]
#[ignore = "requires an offscreen graphics adapter with texture readback"]
fn local_item_and_world_rows_match_across_a_half_block_transition() {
    use super::{PLAIN, View, light, tiled_rectangle};
    use bevy::mesh::MeshTag;
    use voxel_mesh::PackedVertex;
    use voxel_render::VoxelMaterials;
    let mut scene = Scene::new(&[View::Dry], UVec2::splat(View::SIZE));
    scene.clear_fixture();
    let world = scene.app.world_mut();
    let map = world.resource::<BiomeMap>().clone();
    let mut window = BiomeWindow::default();
    let [left, right] = [Biome::Savanna, Biome::RiverValley].map(|b| {
        Arc::new(BiomeTile {
            cells: [b; BiomeTile::CELLS],
        })
    });
    {
        let mut images = world.resource_mut::<Assets<Image>>();
        map.set_palette(&mut images, |b| {
            Some(if b == Biome::Savanna {
                [[203, 176, 80], [144, 154, 49], [57, 153, 175]]
            } else {
                [[107, 183, 88], [62, 146, 63], [42, 145, 181]]
            })
        });
        window.follow(
            IVec2::ZERO,
            &BiomeChanges::default(),
            &map,
            &mut images,
            |p| (p.y == -1).then_some(if p.x < 0 { &left } else { &right }),
        );
    }
    world.insert_resource(window);
    let material = world.resource::<VoxelMaterials>().solid.clone();
    let mut entity = world
        .spawn((MeshMaterial3d(material), Transform::from_xyz(0., 0., -3.5)))
        .id();
    let screen_pitch = 2.0 * 4.51 * (View::FOV * 0.5).tan() / View::SIZE as f32;
    for paint in [2, 4] {
        let world = scene.app.world_mut();
        let vertex = PackedVertex::builder()
            .paint(paint)
            .light(light(0))
            .layer(PLAIN)
            .neighbors(3)
            .build();
        let mesh = world.resource_mut::<Assets<Mesh>>().add(tiled_rectangle(
            4.,
            4.,
            Vec2::splat(4.),
            vertex,
        ));
        world.entity_mut(entity).insert(Mesh3d(mesh));
        let mut sides = [[0u8; 4]; 2];
        scene.readback("half-block seam", |_, image| {
            let color = |x| image.get_color_at(x, View::CENTER).unwrap();
            sides = [20, 44].map(|x| color(x).to_srgba().to_u8_array());
            let [a, b] = [20, 44].map(|x| color(x).to_linear().to_vec3());
            assert!(a.x > b.x);
            for x in 25..=39 {
                let t = (0.5
                    + 2. * (x as f32 - View::CENTER as f32) * screen_pitch)
                    .clamp(0., 1.);
                let actual = color(x).to_linear().to_vec3();
                assert!(
                    actual.abs_diff_eq(a.lerp(b, t), 0.012),
                    "{paint} x={x} {actual:?}, {a:?} -> {b:?}, t={t}"
                );
            }
        });
        let world = scene.app.world_mut();
        let held = PackedVertex::builder()
            .layer(PLAIN)
            .item_light(true)
            .paint(paint)
            .build();
        let shared = world.resource_mut::<Assets<Mesh>>().add(tiled_rectangle(
            4.,
            4.,
            Vec2::splat(4.),
            held,
        ));
        world.entity_mut(entity).insert(Mesh3d(shared));
        for (biome, expected) in
            [Biome::Savanna, Biome::RiverValley].into_iter().zip(sides)
        {
            let tag = MeshTag::new((u32::from(biome as u8) + 1) << 8);
            scene.app.world_mut().entity_mut(entity).insert(tag);
            scene.readback("held swatch",|_,image|{
                for x in [20,32,44] {
                    let actual=image.get_color_at(x,View::CENTER).unwrap().to_srgba().to_u8_array();
                    assert!(actual.into_iter().zip(expected).all(|(a,b)|a.abs_diff(b)<=1),
                        "paint={paint} {biome:?} x={x} {actual:?} != {expected:?}");
                }
            });
        }
        // Construct a fresh instance so its mesh tag cannot mask a terrain lookup.
        let world = scene.app.world_mut();
        world.despawn(entity);
        let material = world.resource::<VoxelMaterials>().solid.clone();
        entity = world
            .spawn((
                MeshMaterial3d(material),
                Transform::from_xyz(0., 0., -3.5),
            ))
            .id();
    }
}

/// Synthetic non-adjacent red, blue and white layers make all three choices
/// observable before optional art ships. Moving the quad origin must not change them.
#[test]
#[ignore = "requires an offscreen graphics adapter with texture readback"]
fn turf_hash_is_stable_across_negative_chunk_seams_and_remeshing() {
    use super::{PLAIN, View, light};
    use bevy::camera::ScalingMode;
    use voxel_mesh::{MeshBuffers, PackedVertex};
    use voxel_render::{MeshBuffersExt, VoxelMaterial, VoxelMaterials};
    let mut scene = Scene::new(&[View::Dry], UVec2::splat(256));
    scene.clear_fixture();
    let camera = scene.views[0].1;
    let world = scene.app.world_mut();
    let material = world.resource::<VoxelMaterials>().solid.clone();
    world
        .resource_mut::<Assets<VoxelMaterial>>()
        .get_mut(&material)
        .unwrap()
        .extension
        .turf_layers = UVec4::new(u32::from(PLAIN), 0, 1, 1);
    world.entity_mut(camera).insert((
        Projection::Orthographic(OrthographicProjection {
            scaling_mode: ScalingMode::FixedVertical {
                viewport_height: 32.,
            },
            ..OrthographicProjection::default_3d()
        }),
        Transform::from_xyz(-32., 5., 0.)
            .looking_at(Vec3::new(-32., 0., 0.), Vec3::NEG_Z),
    ));
    let mut original = Vec::new();
    for split in [false, true] {
        let mut entities = Vec::new();
        for x in if split {
            &[-48., -32.][..]
        } else {
            &[-48.][..]
        } {
            let width = if split { 16. } else { 32. };
            let mut buffers = MeshBuffers::builder()
                .indices(vec![0, 1, 2, 0, 2, 3])
                .build();
            for (u, v) in [(0., 32.), (width, 32.), (width, 0.), (0., 0.)] {
                buffers.push(
                    PackedVertex::builder()
                        .layer(PLAIN)
                        .paint(3)
                        .light(light(0))
                        .face(PackedVertex::face_code(Vec3::Y))
                        .position(Vec3::new(u, 0., v))
                        .uv(Vec2::new(u, v))
                        .build(),
                );
            }
            let world = scene.app.world_mut();
            let mesh = world
                .resource_mut::<Assets<Mesh>>()
                .add(buffers.into_mesh(default()));
            entities.push(
                world
                    .spawn((
                        Mesh3d(mesh),
                        MeshMaterial3d(material.clone()),
                        Transform::from_xyz(*x, 0., -16.),
                    ))
                    .id(),
            );
        }
        scene.readback("turf choices", |_, image| {
            let mut current = Vec::new();
            let mut counts = [0usize; 3];
            for z in 0..32 {
                for x in 0..32 {
                    let c = image
                        .get_color_at(x * 8 + 4, z * 8 + 4)
                        .unwrap()
                        .to_linear();
                    let choice = if c.green > 0.5 {
                        0
                    } else if c.red > 0.5 {
                        1
                    } else {
                        2
                    };
                    counts[choice] += 1;
                    current.push(choice);
                }
            }
            assert!(
                (540..690).contains(&counts[0])
                    && (190..320).contains(&counts[1])
                    && (100..210).contains(&counts[2]),
                "{counts:?}"
            );
            if split {
                assert_eq!(current, original);
            } else {
                original = current;
            }
        });
        for entity in entities {
            scene.app.world_mut().despawn(entity);
        }
    }
}
