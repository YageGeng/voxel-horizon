//! Read back real plant voxels through the terrain, depth and shadow pipelines.
use super::*;
use bevy::mesh::MeshTag;
use voxel_render::IntoPlantMesh;

impl Scene {
    /// Mesh one specimen using the same blockstate and atlas as a streamed chunk.
    pub(super) fn plant(&mut self, species: &str) -> Entity {
        use std::{path::Path, sync::Arc};
        use voxel_assets::ContentRules;
        use voxel_block::BlockId;
        use voxel_chunk::{Chunk, ChunkNeighborhood, LocalPos};
        use voxel_mesh::{ChunkMesher, MeshScratch};
        let rules = ContentRules::load_dir(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/content"),
        )
        .expect("shipped plant rules");
        let registry = &rules.blocks.0;
        let family = registry.default_state(
            registry
                .block_by_name("veloren_flora")
                .expect("flora block"),
        );
        let flower = registry.block_by_name(species).map_or_else(
            || {
                registry
                    .with_property(family, "source_sprite", species)
                    .expect("known species")
            },
            |block| registry.default_state(block),
        );
        let mut chunk = Chunk::Uniform(BlockId::AIR);
        chunk.set(LocalPos::new(0, 0, 0).expect("chunk origin"), flower);
        let data = ChunkMesher {
            registry,
            neighborhood: &ChunkNeighborhood::new(Arc::new(chunk)),
            scratch: &mut MeshScratch::new(),
        }
        .build();
        let world = self.app.world_mut();
        let material = world.resource::<VoxelMaterials>().plants.clone();
        let atlas = world
            .resource::<AssetServer>()
            .load_builder()
            .with_settings(|settings: &mut bevy::image::ImageLoaderSettings| {
                settings.is_srgb = false;
            })
            .load(BlockTextures::PLANT_ATLAS);
        let mesh = world
            .resource_mut::<Assets<Mesh>>()
            .add(data.plants.into_plant_mesh().expect("one specimen"));
        // The fixture uses a synthetic texture array. Supply the real raw plant
        // atlas only to the dedicated material and enable the classic light path.
        {
            let mut materials = world.resource_mut::<Assets<VoxelMaterial>>();
            let mut surface =
                materials.get_mut(&material).expect("plant material");
            surface.extension.plants = Some(atlas);
            surface.extension.features = VoxelFeatures::classic();
        }
        world
            .spawn((Mesh3d(mesh), MeshMaterial3d(material), MeshTag::default()))
            .id()
    }
}

/// An overhead view of crossed planes has no area. Real petals and leaves remain
/// visible looking straight down, including with the depth and motion prepasses.
#[test]
#[ignore = "requires a GPU adapter for offscreen readback"]
fn flowers_have_colored_top_faces_and_consistent_depth() {
    use bevy::core_pipeline::prepass::{
        DepthPrepass, MotionVectorPrepass, NormalPrepass,
    };
    let mut scene = Scene::new(&[View::Dry], UVec2::splat(144));
    scene.clear_fixture();
    let camera = scene.views[0].1;
    let world = scene.app.world_mut();
    *world.get_mut::<Transform>(camera).unwrap() =
        Transform::from_xyz(0.5, 2., 0.5).looking_to(Vec3::NEG_Y, Vec3::NEG_Z);
    let plant = scene.plant("PinkFlower");
    let colors = |image: &Image| {
        let mut counts = [0usize; 2];
        for y in 0..144 {
            for x in 0..144 {
                let c = image.get_color_at(x, y).unwrap().to_srgba();
                if c.red > 1.3 * c.green
                    && c.blue > 1.1 * c.green
                    && c.red > 0.2
                {
                    counts[0] += 1;
                }
                if c.green > 1.15 * c.red
                    && c.green > 1.4 * c.blue
                    && c.green > 0.12
                {
                    counts[1] += 1;
                }
            }
        }
        counts
    };
    let mut reference = [0; 2];
    scene.readback("flower from above", |_, image| {
        reference = colors(image);
        assert!(reference.iter().all(|n| *n > 60), "{reference:?}");
    });
    scene.app.world_mut().entity_mut(camera).insert((
        DepthPrepass,
        NormalPrepass,
        MotionVectorPrepass,
    ));
    scene.readback("plant depth, normals and motion", |_, image| {
        let counts = colors(image);
        for (before, after) in reference.into_iter().zip(counts) {
            assert!(before.abs_diff(after) < 12, "{reference:?} -> {counts:?}");
        }
    });

    // The prepass must not leave a proxy-sized hole in geometry lying
    // between the flower head and its leaves.
    let world = scene.app.world_mut();
    let board = world
        .resource_mut::<Assets<Mesh>>()
        .add(Cuboid::new(3., 0.02, 3.));
    let white = world.resource_mut::<Assets<StandardMaterial>>().add(
        StandardMaterial {
            unlit: true,
            ..default()
        },
    );
    let board = world
        .spawn((
            Mesh3d(board),
            MeshMaterial3d(white),
            Transform::from_xyz(0.5, 0.49, 0.5),
        ))
        .id();
    // Motion vectors belong to the single-sample temporal path. Keep
    // only the depth prepass when comparing ordinary and MSAA coverage.
    scene
        .app
        .world_mut()
        .entity_mut(camera)
        .remove::<(MotionVectorPrepass, NormalPrepass)>();
    for samples in [Msaa::Off, Msaa::Sample4] {
        scene.app.world_mut().entity_mut(camera).insert(samples);
        scene.readback("cut through the stem", |_, image| {
            let [petals, leaves] = colors(image);
            assert!(
                petals > reference[0] / 2 && leaves < reference[1] / 4,
                "{samples:?}, {reference:?} -> {petals} petals, {leaves} leaves"
            );
        });
    }
    scene.app.world_mut().entity_mut(board).despawn();
    for lod in 1..voxel_block::plant::layout::SIDES.len() as u32 {
        scene
            .app
            .world_mut()
            .entity_mut(plant)
            .insert(MeshTag::new(lod));
        scene.readback("lower-detail petals", |_, image| {
            let [petals, _] = colors(image);
            assert!(petals > 40, "LOD {lod} lost the bloom");
        });
    }
}

/// Place the plant above the camera, outside its frustum. Its shadow on a
/// white floor should contain both opaque leaves and real gaps, never a box.
#[test]
#[ignore = "requires a GPU adapter for offscreen readback"]
fn grass_shadow_is_porous_even_outside_the_camera_frustum() {
    use super::ambient::{SUN, SUN_BOTTOM, quadrant};
    let mut scene = Scene::new(&[View::Dry], UVec2::splat(144));
    scene.clear_fixture();
    scene.aim_sun(Vec3::NEG_Y, Vec3::NEG_Z);
    scene.sun(|sun| sun.illuminance = SUN);
    scene.place_views(
        Transform::from_xyz(0.5, 1.6, 0.5).looking_to(Vec3::NEG_Y, Vec3::NEG_Z),
    );
    scene.spawn_ground(&[quadrant(SUN_BOTTOM, 15, 0, false)]);
    let sunlit = scene.pixel("open floor", 72, 72).x;
    assert!(sunlit > 0.05, "sunlit floor {sunlit}");
    let patch = scene.plant("LongGrass");
    scene
        .app
        .world_mut()
        .entity_mut(patch)
        .insert(Transform::from_xyz(0., 3., 0.));
    scene.readback("overhead grass", |_, image| {
        let mut shaded = 0;
        for y in 24..120 {
            for x in 24..120 {
                let c = image.get_color_at(x, y).unwrap().to_linear();
                shaded += usize::from(c.red < sunlit * 0.65);
            }
        }
        assert!(
            (120..5200).contains(&shaded),
            "shadow covers {shaded} pixels"
        );
    });
}

/// The ordinary path recolours live foliage only. Classic keeps fixed atlas RGB.
#[test]
#[ignore = "requires a GPU adapter for offscreen readback"]
fn plant_foliage_uses_the_root_biome() {
    use std::sync::Arc;
    use voxel_chunk::{Biome, BiomeChanges, BiomeTile};
    use voxel_render::{BiomeMap, BiomeWindow};
    let mut scene = Scene::new(&[View::Dry], UVec2::splat(144));
    scene.clear_fixture();
    // The synthetic scene has no ambient lighting. Aim the physical sun at
    // the top faces so both pipelines measure pigment rather than a silhouette.
    scene.aim_sun(Vec3::NEG_Y, Vec3::NEG_Z);
    scene.cast_shadows(false);
    scene.place_views(
        Transform::from_xyz(0.5, 2., 0.5).looking_to(Vec3::NEG_Y, Vec3::NEG_Z),
    );
    let map = scene.app.world().resource::<BiomeMap>().clone();
    let mut window = BiomeWindow::default();
    let tile = Arc::new(BiomeTile {
        cells: [Biome::Meadow; BiomeTile::CELLS],
    });
    window.follow(
        IVec2::ZERO,
        &BiomeChanges::default(),
        &map,
        &mut scene.app.world_mut().resource_mut::<Assets<Image>>(),
        |p| (p == IVec2::ZERO).then_some(&tile),
    );
    scene.app.world_mut().insert_resource(window);
    for kind in [
        "short_grass",
        "tall_grass",
        "fern",
        "meadow_clover",
        "meadow_yarrow",
        "meadow_tussock",
        "poppy",
        "PinkFlower",
    ] {
        let plant = scene.plant(kind);
        // The common fixture uses classic lighting. Explicitly exercise both
        // specializations so fixed RGB cannot accidentally disable local pigments.
        for classic in [false, true] {
            let world = scene.app.world_mut();
            let handle = world.resource::<VoxelMaterials>().plants.clone();
            world
                .resource_mut::<Assets<VoxelMaterial>>()
                .get_mut(&handle)
                .unwrap()
                .extension
                .features
                .classic = classic;
            let mut first = None;
            for rgb in [[224, 32, 16], [16, 224, 32]] {
                map.set_palette(
                    &mut scene.app.world_mut().resource_mut::<Assets<Image>>(),
                    |_| Some([rgb, [0, 0, 255], [0, 0, 255]]),
                );
                scene.readback("palette", |_, image| {
                    let data = image.data.as_ref().unwrap();
                    let Some(reference): Option<&Vec<u8>> = first.as_ref()
                    else {
                        first = Some(data.clone());
                        return;
                    };
                    let changed = data
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .zip(reference.as_chunks::<4>().0)
                        .filter(|(a, b)| a != b)
                        .count();
                    if classic {
                        assert_eq!(
                            changed, 0,
                            "{kind} classic must keep its original pigment"
                        );
                    } else {
                        assert!(
                            changed > 100,
                            "{kind} changed only {changed} pixels"
                        );
                    }
                    if kind == "PinkFlower" {
                        let pink = data
                            .as_chunks::<4>()
                            .0
                            .iter()
                            .zip(reference.as_chunks::<4>().0)
                            .filter(|(a, b)| {
                                a == b
                                    && a[0] > a[1].saturating_add(30)
                                    && a[2] > a[1]
                            })
                            .count();
                        assert!(pink > 60, "{pink} preserved petals");
                    }
                });
            }
        }
        scene.app.world_mut().despawn(plant);
    }
}

/// The projected canopy should stay stable as the GPU switches grids.
#[test]
#[ignore = "requires a GPU adapter for offscreen readback"]
fn plant_lod_preserves_top_coverage() {
    let mut scene = Scene::new(&[View::Dry], UVec2::splat(240));
    scene.clear_fixture();
    scene.place_views(
        Transform::from_xyz(0.5, 2., 0.5).looking_to(Vec3::NEG_Y, Vec3::NEG_Z),
    );
    let camera = scene.views[0].1;
    scene
        .app
        .world_mut()
        .entity_mut(camera)
        .insert(Projection::Orthographic(OrthographicProjection {
            near: -80.,
            scaling_mode: ScalingMode::FixedVertical {
                viewport_height: 1.2,
            },
            ..OrthographicProjection::default_3d()
        }));
    let mut blank = Vec::new();
    scene.readback("clear", |_, image| blank = image.data.clone().unwrap());
    for kind in ["ShortGrass", "LongGrass", "PinkFlower", "Sunflower"] {
        let plant = scene.plant(kind);
        let mut original = 0;
        let mut second = Vec::new();
        for lod in 0..voxel_block::plant::layout::SIDES.len() as u32 {
            scene
                .app
                .world_mut()
                .entity_mut(plant)
                .insert(MeshTag::new(lod));
            scene.readback("lod", |_, image| {
                let area = image
                    .data
                    .as_ref()
                    .unwrap()
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .zip(blank.as_chunks::<4>().0)
                    .filter(|(a, b)| {
                        a.iter().zip(b.iter()).any(|(x, y)| x.abs_diff(*y) > 5)
                    })
                    .count();
                if lod == 0 {
                    original = area;
                } else if lod == 1 {
                    second = image.data.clone().unwrap();
                }
                assert!(
                    original > 500 && area.abs_diff(original) < original / 8,
                    "{kind} LOD {lod}: {original} -> {area}"
                );
            });
        }
        // The specimen at the world origin has rank zero. The first
        // transition step must select LOD 1 without triggering outer fade.
        for (tag, expected) in [(1 << 11, &second), (1 << 3, &blank)] {
            scene
                .app
                .world_mut()
                .entity_mut(plant)
                .insert(MeshTag::new(tag));
            scene.readback("transition and fade bits", |_, image| {
                assert!(
                    image.data.as_ref() == Some(expected),
                    "{kind} tag {tag}"
                );
            });
        }
        scene.app.world_mut().despawn(plant);
    }
}

/// A pending plant upload cannot make regular leaves or other cutouts invisible.
#[test]
#[ignore = "requires a GPU adapter for offscreen readback"]
fn ordinary_cutouts_render_without_a_plant_atlas() {
    use super::ambient::{SUN_BOTTOM, quadrant};

    let mut scene = Scene::new(&[View::Dry], UVec2::splat(65));
    scene.clear_fixture();
    scene.place_views(
        Transform::from_xyz(0.5, 2., 0.5).looking_to(Vec3::NEG_Y, Vec3::NEG_Z),
    );
    let blank = scene.pixel("blank", 32, 32);
    scene.spawn_ground(&[quadrant(SUN_BOTTOM, 15, 0, true)]);
    let solid = scene.pixel("solid reference", 32, 32);
    let world = scene.app.world_mut();
    let layers = world.resource::<VoxelMaterials>().clone();
    let pending = world.resource::<Assets<Image>>().reserve_handle();
    world
        .resource_mut::<Assets<VoxelMaterial>>()
        .get_mut(&layers.plants)
        .unwrap()
        .extension
        .plants = Some(pending);
    for mut material in world
        .query::<&mut MeshMaterial3d<VoxelMaterial>>()
        .iter_mut(world)
    {
        material.0 = layers.cutout.clone();
    }
    let shown = scene.pixel("cutout with plant upload pending", 32, 32);
    assert!(solid.distance(blank) > 0.5);
    assert!(shown.distance(solid) < 0.01, "{shown:?} vs {solid:?}");
}
