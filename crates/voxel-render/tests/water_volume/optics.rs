//! Water optics: ripples and refraction through the scene color copy, the copy's composite
//! matching plain blending where nothing refracts, translucent geometry sharing the
//! transmissive phase with water, shore foam, screen-space reflections and caustics.

use std::ops::Range;

use bevy::time::TimeUpdateStrategy;
use voxel_core::DayTime;
use voxel_mesh::WaterCurrent;
use voxel_render::{HeightLayer, WaterCaustics, WaterReflections};

use super::fog::solid_environment;
use super::*;

/// Side of the square readback targets. Refraction moves the bed by a fraction of a pixel
/// at this size, which still changes pixels along high-contrast edges.
pub(super) const EXTENT: u32 = 256;
/// Height of the top-down eye above the water surface at y = 0.
const EYE: f32 = 6.;
/// The top-down eye.
pub(super) const ABOVE: Vec3 = Vec3::new(0., EYE, 0.);
/// Pure red, for walls the water mirrors.
const RED: Color = Color::linear_rgb(1., 0., 0.);

/// Every view's frame in linear RGB, labeled by view, in a fixed view order.
pub(super) type Frames = Vec<(String, Vec<Vec3>)>;

/// Upward-facing quads in the XZ plane, each `(min corner, max corner, height, vertex)`,
/// sorted back to front for `eye` as the mesher sorts translucent quads.
pub(super) fn horizontal(
    quads: &[(Vec2, Vec2, f32, PackedVertex)],
    eye: Vec3,
) -> Mesh {
    let upward: Vec<_> = quads
        .iter()
        .map(|&(min, max, y, mut vertex)| {
            vertex.face = PackedVertex::face_code(Vec3::Y);
            (min, max, y, vertex)
        })
        .collect();
    faced(&upward, eye)
}

/// Quads laid like [`horizontal`]'s but lit as facing their vertices' own face codes, so a
/// top-down eye sees how each facing is shaded.
pub(super) fn faced(
    quads: &[(Vec2, Vec2, f32, PackedVertex)],
    eye: Vec3,
) -> Mesh {
    let mut buffers = MeshBuffers::builder().build();
    for (i, &(min, max, y, mut vertex)) in quads.iter().enumerate() {
        // The +Z quad of `tiled_rectangle` turned to face +Y, keeping its winding.
        for (corner, uv) in [
            (Vec2::new(max.x, min.y), [1., 0.]),
            (Vec2::new(min.x, min.y), [0., 0.]),
            (Vec2::new(min.x, max.y), [0., 1.]),
            (Vec2::new(max.x, max.y), [1., 1.]),
        ] {
            vertex.position = Vec3::new(corner.x, y, corner.y);
            vertex.uv = Vec2::from_array(uv) * (max - min);
            buffers.push(vertex);
        }
        let base = 4 * i as u32;
        buffers
            .indices
            .extend([0, 1, 2, 0, 2, 3].map(|index| base + index));
        let center = (min + max) / 2.;
        buffers.quad_centers.push(Vec3::new(center.x, y, center.y));
    }
    buffers.sort_back_to_front(eye);
    buffers.into_mesh(RenderAssetUsages::all())
}

/// An unshaded vertex of texture `layer`, marked as water when `water`.
fn face(layer: u16, water: bool) -> PackedVertex {
    PackedVertex::builder()
        .layer(layer)
        .light(light(0))
        .paint(UNSHADED)
        .water(water)
        .build()
}

/// A 16-block square at height `y` of texture `layer`, water when `water`, sorted for `eye`.
fn square(y: f32, layer: u16, water: bool, eye: Vec3) -> Mesh {
    horizontal(
        &[(Vec2::splat(-8.), Vec2::splat(8.), y, face(layer, water))],
        eye,
    )
}

/// The left (x < 0) and right halves of a 16-block square at heights `left` and `right`,
/// of textures `layers`.
fn halves(left: f32, right: f32, layers: [u16; 2]) -> Mesh {
    horizontal(
        &[
            (
                Vec2::new(-8., -8.),
                Vec2::new(0., 8.),
                left,
                face(layers[0], false),
            ),
            (
                Vec2::new(0., -8.),
                Vec2::new(8., 8.),
                right,
                face(layers[1], false),
            ),
        ],
        ABOVE,
    )
}

/// Pixels of a frame inside columns `xs` and rows `ys`, with their indices.
fn region(
    frame: &[Vec3],
    xs: Range<u32>,
    ys: Range<u32>,
) -> impl Iterator<Item = (u32, Vec3)> + '_ {
    ys.flat_map(move |y| xs.clone().map(move |x| y * EXTENT + x))
        .map(|i| (i, *frame.get(i as usize).expect("pixel inside the frame")))
}

/// Mean color of a frame inside columns `xs` and rows `ys`.
pub(super) fn mean(frame: &[Vec3], xs: Range<u32>, ys: Range<u32>) -> Vec3 {
    let (sum, count) = region(frame, xs, ys)
        .fold((Vec3::ZERO, 0.), |(sum, n), (_, c)| (sum + c, n + 1.));
    sum / count
}

/// Largest change of any channel between two frames inside columns `xs` and rows `ys`.
pub(super) fn max_change(
    a: &[Vec3],
    b: &[Vec3],
    xs: Range<u32>,
    ys: Range<u32>,
) -> f32 {
    region(a, xs, ys)
        .map(|(i, c)| {
            let other = b.get(i as usize).expect("frames of equal size");
            (c - *other).abs().max_element()
        })
        .fold(0., f32::max)
}

/// Variance of the brightness of a set of pixel colors.
fn variance(pixels: impl Iterator<Item = Vec3>) -> f32 {
    let values: Vec<f32> = pixels.map(|c| c.element_sum() / 3.).collect();
    let mean = values.iter().sum::<f32>() / values.len() as f32;
    values.iter().map(|v| (v - mean).powi(2)).sum::<f32>() / values.len() as f32
}

/// Brightness of pixel `index` of a frame.
fn brightness(frame: &[Vec3], index: usize) -> f32 {
    frame
        .get(index)
        .expect("pixel inside the frame")
        .element_sum()
        / 3.
}

/// Water reflections of `steps`, without caustics.
fn reflecting(steps: u32) -> WaterFeatures {
    WaterFeatures {
        caustics: false,
        ssr_steps: steps,
    }
}

impl Scene {
    /// Advance one simulation frame and freeze its phase across subsequent GPU readbacks.
    fn advance(&mut self, duration: Duration) {
        self.app
            .insert_resource(TimeUpdateStrategy::ManualDuration(duration));
        self.app.update();
        self.app.insert_resource(TimeUpdateStrategy::ManualDuration(
            Duration::ZERO,
        ));
    }

    /// A single-sample and a multisampled dry view looking straight down from `EYE` blocks
    /// above the water, without the fixture's meshes, water volumes or sunlight, and with
    /// time frozen so successive readbacks see the same ripples.
    pub(super) fn optics() -> Self {
        let mut scene = Self::new(
            &[View::Dry, View::Perspective(Msaa::Sample4, 0.1)],
            UVec2::splat(EXTENT),
        );
        scene.submerge(false);
        scene.clear_fixture();
        scene.place_views(
            Transform::from_translation(ABOVE)
                .looking_to(Vec3::NEG_Y, Vec3::NEG_Z),
        );
        let regions = scene.regions;
        let world = scene.app.world_mut();
        for region in regions {
            world.entity_mut(region).remove::<WaterRegion>();
        }
        for mut sun in world.query::<&mut DirectionalLight>().iter_mut(world) {
            sun.illuminance = 0.;
        }
        world.insert_resource(TimeUpdateStrategy::ManualDuration(
            Duration::ZERO,
        ));
        scene
    }

    /// Moves every view to `transform`. Looking down -Y with screen up toward -Z puts +X on
    /// the screen's right.
    pub(super) fn place_views(&mut self, transform: Transform) {
        for (_, camera, _) in &self.views {
            self.app.world_mut().entity_mut(*camera).insert(transform);
        }
    }

    /// Gives every view the uniform grey test sky of the fog tests.
    fn grey_sky(&mut self) {
        for (_, camera, _) in &self.views {
            let world = self.app.world_mut();
            let environment = solid_environment(world);
            world.entity_mut(*camera).insert(environment);
        }
    }

    /// Bind the packed, animated water strip in place of the fixture's static glass layers.
    fn load_water_flow(&mut self) {
        use voxel_block::FromJson;

        let image = Image::from_buffer(
            include_bytes!(concat!(
                "../../../../assets/content/assets/horizon/",
                "textures/fluid/water_flow.png"
            )),
            ImageType::Extension("png"),
            CompressedImageFormats::NONE,
            true,
            ImageSampler::Default,
            RenderAssetUsages::all(),
        )
        .expect("water_flow texture");
        let meta = McMeta::from_json(include_str!(concat!(
            "../../../../assets/content/assets/horizon/",
            "textures/fluid/water_flow.png.mcmeta"
        )))
        .expect("water_flow animation");
        let mut builder = TextureArrayBuilder::default();
        let id = "fluid/water_flow".parse().expect("valid flow texture ID");
        builder
            .push(&id, &image, Some(&meta))
            .expect("pack the shipped flow strip");
        let strip = builder.finish();
        let world = self.app.world_mut();
        let texture = world.resource_mut::<Assets<Image>>().add(strip.image);
        let frames = world.resource_mut::<Assets<ShaderBuffer>>().add(
            ShaderBuffer::new(strip.animations, RenderAssetUsages::all()),
        );
        let material = world.resource::<VoxelMaterials>().translucent.clone();
        let mut materials = world.resource_mut::<Assets<VoxelMaterial>>();
        let ext = &mut materials
            .get_mut(&material)
            .expect("fixture's translucent material")
            .extension;
        ext.fluid = texture;
        ext.fluid_animations = frames;
    }

    /// Spawns `mesh` with the solid voxel material, or the translucent one when
    /// `translucent`.
    pub(super) fn spawn_voxels(
        &mut self,
        mesh: Mesh,
        translucent: bool,
    ) -> Entity {
        let world = self.app.world_mut();
        let materials = world.resource::<VoxelMaterials>();
        let material = if translucent {
            materials.translucent.clone()
        } else {
            materials.solid.clone()
        };
        let mesh = world.resource_mut::<Assets<Mesh>>().add(mesh);
        world.spawn((Mesh3d(mesh), MeshMaterial3d(material))).id()
    }

    /// Spawns an unlit box of `color` and `size` centered at `center`.
    pub(super) fn spawn_unlit(
        &mut self,
        color: Color,
        size: Vec3,
        center: Vec3,
    ) -> Entity {
        let world = self.app.world_mut();
        let material = world.resource_mut::<Assets<StandardMaterial>>().add(
            StandardMaterial {
                base_color: color,
                unlit: true,
                ..default()
            },
        );
        let mesh = world
            .resource_mut::<Assets<Mesh>>()
            .add(Cuboid::from_size(size));
        world
            .spawn((
                Mesh3d(mesh),
                MeshMaterial3d(material),
                Transform::from_translation(center),
            ))
            .id()
    }

    /// Every view's frame in linear RGB, in a fixed view order, once the frame settles.
    pub(super) fn frames(&mut self, label: &str) -> Frames {
        let mut frames = Vec::new();
        self.readback(label, |view, image| {
            let pixels = (0..EXTENT * EXTENT)
                .map(|i| {
                    image
                        .get_color_at(i % EXTENT, i / EXTENT)
                        .expect("pixel")
                        .to_linear()
                        .to_vec3()
                })
                .collect();
            frames.push((format!("{view:?}"), pixels));
        });
        frames.sort_by(|a, b| a.0.cmp(&b.0));
        frames
    }

    /// Every view's mean color over the central square of side `2 × half` pixels.
    fn center_means(&mut self, label: &str, half: u32) -> Vec<(String, Vec3)> {
        let span = EXTENT / 2 - half..EXTENT / 2 + half;
        self.frames(label)
            .into_iter()
            .map(|(view, frame)| {
                (view, mean(&frame, span.clone(), span.clone()))
            })
            .collect()
    }

    /// Pixel of world `point` in the first view, as `(column, row)`, which every view shares
    /// as they stand at the same pose. Needs a rendered frame, which sizes the viewport.
    pub(super) fn screen(&mut self, point: Vec3) -> UVec2 {
        let camera = self.views.first().expect("a view").1;
        let world = self.app.world_mut();
        let (camera, transform) = world
            .query::<(&Camera, &GlobalTransform)>()
            .get(world, camera)
            .expect("view camera");
        camera
            .world_to_viewport(transform, point)
            .expect("point in view")
            .as_uvec2()
    }

    /// Index into a frame of the pixel of world `point`; see [`Self::screen`].
    pub(super) fn screen_index(&mut self, point: Vec3) -> usize {
        let pixel = self.screen(point);
        (pixel.y * EXTENT + pixel.x) as usize
    }
}

/// Ripples sway the bed seen through deep water, but leave water under half a block alone.
#[test]
#[ignore = "requires a graphics adapter; run with --ignored"]
fn refraction_sways_deep_beds_only() {
    let mut scene = Scene::optics();
    // Advance a quarter second every frame to sample independent ripple phases.
    scene
        .app
        .insert_resource(TimeUpdateStrategy::ManualDuration(
            Duration::from_millis(250),
        ));
    // One-block stripes, white and dark, three blocks deep on the left and half a block
    // deep on the right.
    let stripes: Vec<_> = (0..16)
        .map(|i| {
            let x = -8. + i as f32;
            let depth = if x < 0. { -3. } else { -0.5 };
            let layer = if i % 2 == 0 { PLAIN } else { DIM };
            (
                Vec2::new(x, -8.),
                Vec2::new(x + 1., 8.),
                depth,
                face(layer, false),
            )
        })
        .collect();
    scene.spawn_voxels(horizontal(&stripes, ABOVE), false);
    scene.spawn_voxels(square(0., CLEAR, true, ABOVE), true);
    scene.water_optics(true, WaterFeatures::default());

    let first = scene.frames("ripples now");
    let later = scene.frames("ripples later");
    let rows = 16..EXTENT - 16;
    for ((view, a), (_, b)) in first.iter().zip(&later) {
        let deep = max_change(a, b, 16..EXTENT / 2 - 16, rows.clone());
        let shallow =
            max_change(a, b, EXTENT / 2 + 16..EXTENT - 16, rows.clone());
        assert!(deep > 0.05, "{view}: deep bed changed at most {deep}");
        assert!(
            shallow < 0.3 * deep,
            "{view}: shallow bed changed {shallow}, deep {deep}"
        );
    }
}

/// Red glass above the water, in the same mesh and sorted like terrain, still tints what
/// lies under it, with or without water optics: the opaque optics surface draws before the
/// pane and never covers it.
#[test]
#[ignore = "requires a graphics adapter; run with --ignored"]
fn glass_in_front_of_water_still_blends() {
    let mut scene = Scene::optics();
    scene.spawn_voxels(square(-3., DIM, false, ABOVE), false);
    // Layer 0 is the red pane, one block above the water. Quads sort by their centers, so
    // the pane spans the water's square to sort in front of it, as the mesher would put a
    // pane nearer the eye than the water's center.
    let surface = horizontal(
        &[
            (Vec2::splat(-8.), Vec2::splat(8.), 0., face(CLEAR, true)),
            (Vec2::splat(-8.), Vec2::splat(8.), 1., face(0, false)),
        ],
        ABOVE,
    );
    scene.spawn_voxels(surface, true);
    let blended = scene.center_means("glass over blended water", 8);
    scene.water_optics(true, WaterFeatures::default());
    let optics = scene.center_means("glass over water optics", 8);
    for ((view, blended), (_, optics)) in blended.iter().zip(&optics) {
        for color in [blended, optics] {
            assert!(color.x > color.y + 0.05, "{view}: {color}");
        }
        assert!(
            blended.abs_diff_eq(*optics, 0.05),
            "{view}: blended {blended}, optics {optics}"
        );
    }
}

/// A tagged wall must hide refracting water and glass, including through a wet camera.
#[test]
#[ignore = "requires a graphics adapter for water and glass occlusion"]
fn horizon_wall_blocks_glass_and_refraction_in_both_views() {
    use bevy::core_pipeline::prepass::DepthPrepass;
    use bevy::mesh::MeshTag;

    let mut scene = Scene::optics();
    let eye = Vec3::new(0., 170., 0.);
    let ray = Vec3::new(0., -1., -1.);
    scene
        .place_views(Transform::from_translation(eye).looking_to(ray, Vec3::Y));
    // The center ray crosses the red wall at 140, blue glass at 150 and water at 170.
    let at = |distance| Transform::from_translation(eye + ray * distance);
    let wall =
        scene.spawn_voxels(packed_rectangle(16., 16., face(0, false)), false);
    let glass =
        scene.spawn_voxels(packed_rectangle(16., 16., face(1, false)), true);
    let water = scene.spawn_voxels(square(0., CLEAR, true, eye), true);
    let world = scene.app.world_mut();
    let cutout = world.resource::<VoxelMaterials>().cutout.clone();
    world.entity_mut(wall).insert((
        at(140.),
        MeshTag::new(0x8001_0006),
        MeshMaterial3d(cutout),
    ));
    world.entity_mut(glass).insert(at(150.));
    world.entity_mut(water).insert(at(170.));
    world.spawn(WaterRegion::from(vec![Aabb {
        min: eye - Vec3::splat(8.),
        max: eye + Vec3::splat(8.),
    }]));
    for (_, camera, _) in &scene.views {
        world.entity_mut(*camera).insert(DepthPrepass);
    }
    for wet in [false, true] {
        // Switch the multisampled camera to HDR while keeping the other one dry and LDR.
        if wet {
            scene.submerge(true);
            scene
                .app
                .world_mut()
                .entity_mut(scene.views[1].1)
                .insert(bevy::camera::Hdr);
        }
        for copy in [false, true] {
            scene.water_optics(copy, WaterFeatures::default());
            let [bare, behind, front, beyond] = [
                (140., 150., Visibility::Hidden),
                (140., 150., Visibility::Inherited),
                (140., 130., Visibility::Inherited),
                (152., 150., Visibility::Inherited),
            ]
            .map(|(distance, pane, visible)| {
                let world = scene.app.world_mut();
                world.entity_mut(wall).insert(at(distance));
                world.entity_mut(glass).insert((at(pane), visible));
                world.entity_mut(water).insert(visible);
                scene.center_means("horizon opacity", 2)
            });
            for (i, (view, color)) in bare.iter().enumerate() {
                assert!(color.x > 0.2, "{view}: missing red wall {color}");
                assert!(
                    color.abs_diff_eq(behind[i].1, 0.01),
                    "{view}: rear transparency changed {color} to {:?}",
                    behind[i].1
                );
                // Confirm that a blue pane is genuinely visible on either side of the cut.
                for blue in [front[i].1, beyond[i].1] {
                    assert!(
                        blue.z > color.z + 0.1,
                        "{view}: missing glass {blue}"
                    );
                }
            }
        }
    }
}

/// Switching water optics on and off keeps the water drawn in every frame.
#[test]
#[ignore = "requires a graphics adapter; run with --ignored"]
fn optics_toggle_keeps_water_visible() {
    let mut scene = Scene::optics();
    scene.spawn_voxels(square(-3., DIM, false, ABOVE), false);
    let bare = scene.center_means("bed without water", 8);
    scene.spawn_voxels(square(0., CLEAR, true, ABOVE), true);
    for (label, on) in [("off", false), ("on", true), ("off again", false)] {
        scene.water_optics(on, WaterFeatures::default());
        let water = scene.center_means(label, 8);
        for ((view, bare), (_, water)) in bare.iter().zip(&water) {
            assert!(
                (water - bare).abs().max_element() > 0.02,
                "{label} {view}: water {water} looks like the bare bed {bare}"
            );
            assert!(water.max_element() > 0.02, "{label} {view}: {water}");
        }
    }
}

/// Over a uniform bed, where refraction cannot change the bed's color, the optics path
/// matches plain blending under dense haze: the copy's bed, fogged in the opaque pass, is
/// not fogged again.
#[test]
#[ignore = "requires a graphics adapter; run with --ignored"]
fn optics_match_blending_without_ripples() {
    let mut scene = Scene::optics();
    scene.grey_sky();
    scene.write_fog(
        TerrainFog::builder()
            .haze(HeightLayer {
                density: 0.05,
                floor: 100.,
                height: 48.,
            })
            .build(),
    );
    scene.spawn_voxels(square(-8., DIM, false, ABOVE), false);
    scene.spawn_voxels(square(0., CLEAR, true, ABOVE), true);
    let blended = scene.center_means("blended under haze", 16);
    scene.water_optics(true, WaterFeatures::default());
    let optics = scene.center_means("optics under haze", 16);
    for ((view, blended), (_, optics)) in blended.iter().zip(&optics) {
        assert!(
            blended.abs_diff_eq(*optics, 0.01),
            "{view}: blended {blended}, optics {optics}"
        );
    }
}

/// Water a third of a block deep foams white, water three blocks deep does not, and foam
/// appears only on the optics path.
#[test]
#[ignore = "requires a graphics adapter; run with --ignored"]
fn shallow_shores_foam_white() {
    let mut scene = Scene::optics();
    // Sunlight from the side, so its mirror image stays out of view.
    scene.aim_sun(Vec3::new(1., -1., 0.), Vec3::Z);
    scene.spawn_voxels(halves(-3., -0.3, [DIM, DIM]), false);
    scene.spawn_voxels(square(0., CLEAR, true, ABOVE), true);
    // Mean brightness of the deep (left) and shallow (right) halves' centers.
    let depths = |scene: &mut Scene, label: &str| {
        let rows = EXTENT / 2 - 8..EXTENT / 2 + 8;
        scene
            .frames(label)
            .into_iter()
            .map(|(view, frame)| {
                let deep =
                    mean(&frame, 56..72, rows.clone()).element_sum() / 3.;
                let shallow =
                    mean(&frame, 184..200, rows.clone()).element_sum() / 3.;
                (view, deep, shallow)
            })
            .collect::<Vec<_>>()
    };
    for (view, deep, shallow) in depths(&mut scene, "blended shore") {
        assert!(
            (shallow - deep).abs() < 0.05,
            "{view}: blended deep {deep}, shallow {shallow}"
        );
    }
    scene.water_optics(true, WaterFeatures::default());
    for (view, deep, shallow) in depths(&mut scene, "foaming shore") {
        assert!(
            shallow > deep + 0.15,
            "{view}: deep {deep}, shallow {shallow}"
        );
    }
}

/// A shallow stream keeps its animated pigment instead of turning into a solid white bank.
#[test]
#[ignore = "requires a graphics adapter; run with --ignored"]
fn waterfall_runoff_preserves_flow_under_shore_optics() {
    let mut scene = Scene::optics();
    scene.aim_sun(Vec3::new(1., -1., 0.), Vec3::Z);
    scene.water_optics(true, WaterFeatures::default());
    scene.spawn_voxels(square(-0.15, DIM, false, ABOVE), false);
    // Both arrays have the same red fixture at layer zero. Only the flow bit changes.
    let still = scene.spawn_voxels(square(0., 0, true, ABOVE), true);
    let shore = scene.center_means("shallow still bank", 48);
    scene.app.world_mut().despawn(still);
    let mut flowing = face(0, true);
    flowing.flowing = true;
    let impact = scene.spawn_voxels(
        horizontal(&[(Vec2::splat(-8.), Vec2::splat(8.), 0., flowing)], ABOVE),
        true,
    );
    let runoff = scene.center_means("shallow waterfall runoff", 48);
    for ((view, shore), (_, stream)) in shore.iter().zip(&runoff) {
        assert!(
            stream.x > stream.y + 0.1 && shore.y > stream.y + 0.1,
            "{view}: shore {shore}, stream {stream}"
        );
    }
    // At the outer edge of the landing, the fluid shares the pool's normal coverage
    // and has no AO darkening, even though it still samples the flow array.
    scene.app.world_mut().despawn(impact);
    flowing.light &= !3;
    scene.spawn_voxels(
        horizontal(&[(Vec2::splat(-8.), Vec2::splat(8.), 0., flowing)], ABOVE),
        true,
    );
    let quiet = scene.center_means("outer edge of the landing", 48);
    for ((view, shore), (_, edge)) in shore.iter().zip(&quiet) {
        assert!(
            shore.abs_diff_eq(*edge, 0.02),
            "{view}: shore {shore}, edge {edge}"
        );
    }
}

/// Changing only depth isolates transmission from the coverage of the two
/// sprites. The faster ray should lose more contrast while the pool stays clear.
#[test]
#[ignore = "requires a graphics adapter; run with --ignored"]
fn waterfall_extinction_uses_the_bed_path_and_current() {
    let mut scene = Scene::optics();
    scene.water_optics(true, WaterFeatures::default());
    let contrast = |scene: &mut Scene, depth: f32, fast: bool| {
        let bed =
            scene.spawn_voxels(halves(-depth, -depth, [PLAIN, DIM]), false);
        let mut water = face(CLEAR, true);
        water.flowing = true;
        water.current = Some(WaterCurrent {
            velocity: if fast { Vec3::X } else { Vec3::ZERO },
            impact: false,
            still_layer: CLEAR,
        });
        let surface = scene.spawn_voxels(
            horizontal(
                &[(Vec2::splat(-8.), Vec2::splat(8.), 0., water)],
                ABOVE,
            ),
            true,
        );
        let samples = scene
            .frames("water over a split bed")
            .into_iter()
            .map(|(view, frame)| {
                let bright = mean(&frame, 64..96, 112..144).x;
                let dark = mean(&frame, 160..192, 112..144).x;
                (view, bright - dark)
            })
            .collect::<Vec<_>>();
        scene.app.world_mut().despawn(surface);
        scene.app.world_mut().despawn(bed);
        samples
    };
    for fast in [false, true] {
        let shallow = contrast(&mut scene, 1., fast);
        let deeper = contrast(&mut scene, 2.25, fast);
        for ((view, near), (_, far)) in shallow.into_iter().zip(deeper) {
            let ratio = far / near;
            assert!(near > 0.08, "{view}: shallow bed lost all detail: {near}");
            let range = if fast { 0.4..0.75 } else { 0.84..0.98 };
            assert!(
                range.contains(&ratio),
                "{view}: fast={fast}, contrast {near} to {far}, ratio {ratio}"
            );
        }
    }
}

/// A deep landing churns even where a bank cannot foam. With a static
/// texture and no sunlight the animation comes from the impact mask alone.
#[test]
#[ignore = "requires a graphics adapter; run with --ignored"]
fn waterfall_foam_is_local_and_moves_over_a_deep_bed() {
    let mut scene = Scene::optics();
    scene.water_optics(true, WaterFeatures::default());
    scene.spawn_voxels(square(-5., DIM, false, ABOVE), false);
    let patch = |impact| {
        let mut vertex = face(0, true);
        vertex.flowing = true;
        vertex.current = Some(WaterCurrent {
            velocity: Vec3::X,
            impact,
            still_layer: CLEAR,
        });
        vertex
    };
    scene.spawn_voxels(
        horizontal(
            &[
                (Vec2::splat(-8.), Vec2::new(0., 8.), 0., patch(false)),
                (Vec2::new(0., -8.), Vec2::splat(8.), 0., patch(true)),
            ],
            ABOVE,
        ),
        true,
    );
    let first = scene.frames("deep pool and impact");
    scene.advance(Duration::from_millis(150));
    for ((view, at_rest), (_, later)) in
        first.into_iter().zip(scene.frames("rolling foam"))
    {
        let pool = mean(&at_rest, 48..100, 96..160).y;
        let churn = mean(&at_rest, 156..208, 96..160).y;
        assert!(
            churn > pool + 0.04,
            "{view}: deep impact {churn}, stream {pool}"
        );
        let steady = max_change(&at_rest, &later, 48..100, 96..160);
        let moving = max_change(&at_rest, &later, 156..208, 96..160);
        assert!(
            moving > steady + 0.025,
            "{view}: foam changed {moving}, plain water {steady}"
        );
    }
}

/// The real animated strip and ripple field must be independent of where
/// an inclined, turning current is split into independently placed chunks.
#[test]
#[ignore = "requires a graphics adapter; run with --ignored"]
fn waterfall_turn_is_continuous_through_a_negative_chunk_boundary() {
    let mut scene = Scene::optics();
    scene.load_water_flow();
    scene.water_optics(true, WaterFeatures::default());
    scene.spawn_voxels(halves(-3., -3., [PLAIN, DIM]), false);
    let sheet = |lo: f32, hi: f32, origin: f32| {
        let mut buffers = MeshBuffers::builder()
            .indices(vec![0, 1, 2, 0, 2, 3])
            .build();
        for (x, z) in [(hi, -4.), (lo, -4.), (lo, 4.), (hi, 4.)] {
            let mut v = face(0, true);
            v.position = Vec3::new(x - origin, -x * 0.25, z);
            v.face = PackedVertex::TILTED;
            v.flowing = true;
            let t = (x + 4.) / 8.;
            v.current = Some(WaterCurrent {
                velocity: Vec3::new(1. - t, 0., t) * (6. / 7.),
                impact: false,
                still_layer: CLEAR,
            });
            buffers.push(v);
        }
        buffers.into_mesh(RenderAssetUsages::all())
    };
    let single = scene.spawn_voxels(sheet(-4., 4., 0.), true);
    // Sample a moving, nonzero phase. A frozen or uniform sample cannot
    // establish that the texture continues through the shared edge.
    let initial = scene.frames("bend before the current advances");
    scene.advance(Duration::from_millis(150));
    let whole = scene.frames("inclined bend");
    for ((view, start), (_, later)) in initial.iter().zip(&whole) {
        let motion = max_change(start, later, 112..144, 48..208);
        assert!(
            motion > 0.025,
            "{view}: the bend is not moving, change {motion}"
        );
    }
    scene.app.world_mut().despawn(single);
    let left = scene.spawn_voxels(sheet(-4., 0., -32.), true);
    scene
        .app
        .world_mut()
        .entity_mut(left)
        .insert(Transform::from_xyz(-32., 0., 0.));
    scene.spawn_voxels(sheet(0., 4., 0.), true);
    for ((view, first), (_, split)) in
        whole.into_iter().zip(scene.frames("split bend"))
    {
        let change = region(&first, 112..144, 48..208)
            .zip(region(&split, 112..144, 48..208))
            .map(|((_, a), (_, b))| (a - b).abs().max_element())
            .sum::<f32>()
            / (32. * 160.);
        assert!(
            change < 0.005,
            "{view}: a chunk seam changed the bend by {change}"
        );
    }
}

/// The real flow strip must travel downward, not freeze, reverse or scroll twice as fast.
#[test]
#[ignore = "requires a graphics adapter; run with --ignored"]
fn waterfall_animation_moves_down_the_wall() {
    let mut scene = Scene::optics();
    scene.place_views(Transform::from_xyz(0., 0., EYE));
    scene.load_water_flow();
    // A front-on wall makes screen Y and increasing V coincide. The camera sees
    // two repeats over four blocks, exactly the density of the meshed column.
    let mut flowing = face(0, true);
    flowing.flowing = true;
    // Mesh the production current so this also checks the packed +Z
    // projection on an actual vertically moving sheet.
    flowing.current = Some(WaterCurrent {
        velocity: Vec3::new(0., -1., 1.),
        impact: false,
        still_layer: CLEAR,
    });
    scene.spawn_voxels(tiled_rectangle(8., 8., Vec2::splat(4.), flowing), true);
    let before = scene.frames("flowing wall at rest time");
    scene.advance(Duration::from_millis(150));
    let after = scene.frames("flowing wall three animation frames later");
    let shift =
        scene.screen(Vec3::NEG_Y * (6. / 32.)).y - scene.screen(Vec3::ZERO).y;
    for ((view, first), (_, second)) in before.iter().zip(&after) {
        // Matching highlights have lower mean absolute error than the stationary
        // sample or the same displacement upward. Stay clear of the screen edge.
        let error = |row: u32| {
            region(first, 48..208, 48..208)
                .zip(region(second, 48..208, row..row + 160))
                .map(|((_, a), (_, b))| (a - b).abs().element_sum())
                .sum::<f32>()
                / (3. * 160. * 160.)
        };
        let [up, still, down, double] =
            [48 - shift, 48, 48 + shift, 48 + 2 * shift].map(error);
        assert!(
            down < 0.8 * up.min(still).min(double),
            "{view}: shift {shift} px, errors up {up}, still {still}, down {down}, double {double}"
        );
    }
}

/// Seen from low over the water, a bank three blocks ahead foams only at its foot: the
/// water in front of it is three blocks of water away from the bank along the view ray,
/// however little it rises above the bed there.
#[test]
#[ignore = "requires a graphics adapter; run with --ignored"]
fn foam_stays_at_the_bank_at_grazing_angles() {
    let mut scene = Scene::optics();
    let eye = Vec3::new(0., 1., 10.);
    scene.place_views(
        Transform::from_translation(eye)
            .looking_at(Vec3::new(0., 0., -8.), Vec3::Y),
    );
    scene.aim_sun(Vec3::new(1., -1., 0.), Vec3::Z);
    // A bed one block down, and a bank rising out of the water at z = -8.
    scene.spawn_voxels(square(-1., DIM, false, eye), false);
    let bank =
        scene.spawn_voxels(packed_rectangle(16., 4., face(DIM, false)), false);
    scene
        .app
        .world_mut()
        .entity_mut(bank)
        .insert(Transform::from_xyz(0., 1., -8.));
    scene.spawn_voxels(square(0., CLEAR, true, eye), true);
    let blended = scene.frames("bank without optics");
    // Three blocks in front of the bank, and open water nine blocks in front of it.
    let near_bank = scene.screen_index(Vec3::new(0., 0., -5.));
    let open = scene.screen_index(Vec3::new(0., 0., 1.));
    scene.water_optics(true, WaterFeatures::default());
    let optics = scene.frames("bank with optics");
    for ((view, blended), (_, optics)) in blended.iter().zip(&optics) {
        // Foam would whiten the water near the bank by about a tenth; elsewhere the optics
        // leave the water as bright as blending did, or a little darker.
        let near =
            brightness(optics, near_bank) - brightness(blended, near_bank);
        let far = brightness(optics, open) - brightness(blended, open);
        assert!(
            near < 0.05,
            "{view}: optics brightened water near the bank by {near}, open water by {far}"
        );
    }
}

/// Sloped flowing water ripples around its own slope: the bed under it moves with the
/// ripples, not by a constant shift toward the downhill side.
#[test]
#[ignore = "requires a graphics adapter; run with --ignored"]
fn sloped_water_refracts_without_a_constant_shift() {
    let mut scene = Scene::optics();
    // A bed four blocks down, white for x < 0 and dark beyond, under water that falls
    // toward +X.
    scene.spawn_voxels(halves(-4., -4., [PLAIN, DIM]), false);
    let slope = scene.spawn_voxels(square(0., CLEAR, true, ABOVE), true);
    scene
        .app
        .world_mut()
        .entity_mut(slope)
        .insert(Transform::from_rotation(Quat::from_rotation_z(-0.5)));
    // Mean column of the bed's edge over the middle rows, from the share of white across
    // each row between its known white and dark ends.
    let edge = |frame: &[Vec3]| {
        let rows = 64..EXTENT - 64;
        let count = rows.len() as f32;
        rows.map(|y| {
            let at = |x: u32| brightness(frame, (y * EXTENT + x) as usize);
            let (bright, dark) = (at(40), at(EXTENT - 40));
            (48..EXTENT - 48)
                .map(|x| ((at(x) - dark) / (bright - dark)).clamp(0., 1.))
                .sum::<f32>()
        })
        .sum::<f32>()
            / count
    };
    let blended = scene.frames("sloped water without optics");
    scene.water_optics(true, WaterFeatures::default());
    let optics = scene.frames("sloped water with optics");
    for ((view, blended), (_, optics)) in blended.iter().zip(&optics) {
        let shift = edge(optics) - edge(blended);
        assert!(
            shift.abs() < 0.4,
            "{view}: the bed's edge moved {shift} pixels with optics"
        );
    }
}

/// Screen-space reflections mirror a red wall standing beyond the water, fall back to the
/// sky where the wall is gone, and without steps leave only the sky reflection.
#[test]
#[ignore = "requires a graphics adapter; run with --ignored"]
fn ssr_mirrors_a_wall_and_falls_back_to_sky() {
    let mut scene = Scene::optics();
    let eye = Vec3::new(0., 2., 10.);
    scene.grey_sky();
    scene.place_views(
        Transform::from_translation(eye)
            .looking_at(Vec3::new(0., 0., -10.), Vec3::Y),
    );
    scene.spawn_voxels(square(-4., PLAIN, false, eye), false);
    scene.spawn_voxels(square(0., CLEAR, true, eye), true);
    let wall_size = Vec3::new(20., 8., 0.5);
    let wall_center = Vec3::new(0., 4., -10.);
    let wall = scene.spawn_unlit(RED, wall_size, wall_center);
    scene.water_optics(true, reflecting(WaterReflections::Low.steps()));
    let marched = scene.frames("wall mirrored");

    // Where the water mirrors the wall's middle, and the rows that see only water: the
    // water's near edge lies below the frame.
    let mirror = scene.screen_index(Vec3::new(0., -3., -10.));
    let far_row = scene.screen(Vec3::new(0., 0., -7.)).y;
    let near_row = scene.screen(Vec3::new(0., 0., 7.)).y.min(EXTENT);
    let (water_columns, water_rows) = (32..EXTENT - 32, far_row..near_row);
    let at = |frame: &[Vec3]| {
        *frame.get(mirror).expect("mirror pixel inside the frame")
    };

    // Without the wall the same pixel mirrors the grey sky: the wall adds red, not green.
    scene.app.world_mut().despawn(wall);
    let sky = scene.frames("wall gone");
    for ((view, marched), (_, sky)) in marched.iter().zip(&sky) {
        let (wall, sky) = (at(marched), at(sky));
        assert!(
            wall.x > sky.x + 0.05 && wall.y < sky.y + 0.01,
            "{view}: mirrored wall {wall}, sky {sky}"
        );
    }

    // Steps off: the sky alone, whether or not the wall stands there.
    scene.spawn_unlit(RED, wall_size, wall_center);
    scene.water_optics(true, reflecting(0));
    let unmarched = scene.frames("steps off");
    for ((view, sky), (_, unmarched)) in sky.iter().zip(&unmarched) {
        let change = max_change(
            sky,
            unmarched,
            water_columns.clone(),
            water_rows.clone(),
        );
        assert!(change < 0.01, "{view}: sky reflection changed by {change}");
    }
}

/// A red wall far across the water, whose mirrored ray runs some seventy blocks, still
/// shows in the reflection: the march reaches its whole range with steps fine enough to
/// confirm the hit.
#[test]
#[ignore = "requires a graphics adapter; run with --ignored"]
fn ssr_mirrors_distant_terrain() {
    let mut scene = Scene::optics();
    let eye = Vec3::new(0., 2., 0.);
    scene.grey_sky();
    scene.place_views(
        Transform::from_translation(eye).looking_to(Vec3::NEG_Z, Vec3::Y),
    );
    scene.spawn_voxels(square(-2., PLAIN, false, eye), false);
    scene.spawn_voxels(square(0., CLEAR, true, eye), true);
    let wall = scene.spawn_unlit(
        RED,
        Vec3::new(200., 60., 1.),
        Vec3::new(0., 20., -76.),
    );
    scene.water_optics(true, reflecting(WaterReflections::High.steps()));
    let mirrored = scene.frames("distant wall mirrored");
    // The water six blocks ahead mirrors the wall seventy blocks beyond it.
    let mirror = scene.screen_index(Vec3::new(0., 0., -6.));
    let at = |frame: &[Vec3]| {
        *frame.get(mirror).expect("mirror pixel inside the frame")
    };
    scene.app.world_mut().despawn(wall);
    let sky = scene.frames("distant wall gone");
    for ((view, mirrored), (_, sky)) in mirrored.iter().zip(&sky) {
        let (wall, sky) = (at(mirrored), at(sky));
        assert!(
            wall.x > sky.x + 0.05 && wall.y < sky.y + 0.01,
            "{view}: mirrored distant wall {wall}, sky {sky}"
        );
    }
}

/// Caustics ripple the light on a shallow bed seen through the water, keep its mean
/// brightness, and vanish where something shades the water from the sun.
#[test]
#[ignore = "requires a graphics adapter; run with --ignored"]
fn caustics_ripple_shallow_beds_in_sunlight() {
    let mut scene = Scene::optics();
    // Sunlight from the side, so its mirror image stays out of view, at midday.
    scene.aim_sun(Vec3::new(1., -2., 0.), Vec3::Z);
    scene.app.insert_resource(DayTime {
        ticks: DayTime::DAY / 2,
        advance: false,
    });
    scene.spawn_voxels(square(-2., DIM, false, ABOVE), false);
    scene.spawn_voxels(square(0., CLEAR, true, ABOVE), true);
    let lit = |caustics| WaterFeatures {
        caustics,
        ssr_steps: 0,
    };
    // A patch wider than one caustic line spacing.
    let patch = EXTENT / 2 - 48..EXTENT / 2 + 48;
    let measure = |scene: &mut Scene, label: &str| {
        scene
            .frames(label)
            .into_iter()
            .map(|(view, frame)| {
                let pixels: Vec<_> =
                    region(&frame, patch.clone(), patch.clone())
                        .map(|(_, c)| c)
                        .collect();
                let mean = pixels.iter().sum::<Vec3>() / pixels.len() as f32;
                (view, mean, variance(pixels.into_iter()), frame)
            })
            .collect::<Vec<_>>()
    };
    scene.water_optics(true, lit(false));
    let plain = measure(&mut scene, "bed without caustics");
    scene.water_optics(true, lit(true));
    let rippled = measure(&mut scene, "bed with caustics");
    for ((view, mean, spread, _), (_, rippled_mean, rippled_spread, _)) in
        plain.iter().zip(&rippled)
    {
        assert!(
            *rippled_spread > 2. * spread + 1e-6,
            "{view}: variance {spread} without caustics, {rippled_spread} with"
        );
        let change = (rippled_mean - mean).abs() / mean.max(Vec3::splat(1e-3));
        assert!(
            change.max_element() < 0.05,
            "{view}: mean {mean} without caustics, {rippled_mean} with"
        );
    }

    // A plate high above shades the water: caustics need direct sunlight.
    scene.spawn_unlit(
        Color::BLACK,
        Vec3::new(30., 0.5, 30.),
        Vec3::new(0., 10., 0.),
    );
    let shaded = measure(&mut scene, "shaded with caustics");
    scene.water_optics(true, lit(false));
    let shaded_plain = measure(&mut scene, "shaded without caustics");
    let rows = 16..EXTENT - 16;
    for ((view, .., a), (.., b)) in shaded.iter().zip(&shaded_plain) {
        let change = max_change(a, b, rows.clone(), rows.clone());
        assert!(change < 0.01, "{view}: shaded caustics changed {change}");
    }
}

/// Under water, caustics ripple a wall below the surface, leave the wall above it alone,
/// and vanish at night.
#[test]
#[ignore = "requires a graphics adapter; run with --ignored"]
fn underwater_caustics_only_below_the_surface() {
    let mut scene = Scene::new(
        &[
            View::Perspective(Msaa::Off, 0.1),
            View::Perspective(Msaa::Sample4, 0.1),
        ],
        UVec2::splat(EXTENT),
    );
    scene.clear_fixture();
    scene.submerge(true);
    scene.aim_sun(Vec3::new(1., -2., 0.), Vec3::Z);
    scene.place_views(Transform::from_xyz(0., -1., 0.));
    let [pool, other] = scene.regions;
    let cameras: Vec<_> = scene.views.iter().map(|view| view.1).collect();
    let world = scene.app.world_mut();
    world.insert_resource(TimeUpdateStrategy::ManualDuration(Duration::ZERO));
    world.insert_resource(DayTime {
        ticks: DayTime::DAY / 2,
        advance: false,
    });
    world.entity_mut(other).remove::<WaterRegion>();
    world.entity_mut(pool).insert(WaterRegion::from(vec![Aabb {
        min: Vec3::splat(-20.),
        max: Vec3::new(20., 0., 20.),
    }]));
    for &camera in &cameras {
        world
            .get_mut::<CameraEnvironment>(camera)
            .expect("fixture camera has an environment")
            .water_surface = 0.;
    }
    // Caustics multiply the wall's light. Mid-grey avoids clipping white highlights
    // or losing the modulation of dark texels in the readback six blocks away.
    let wall = scene
        .spawn_voxels(packed_rectangle(12., 10., face(GREY, false)), false);
    scene
        .app
        .world_mut()
        .entity_mut(wall)
        .insert(Transform::from_xyz(0., -1., -6.));
    let caustics = |scene: &mut Scene, on: bool| {
        for &camera in &cameras {
            let mut entity = scene.app.world_mut().entity_mut(camera);
            if on {
                entity.insert(WaterCaustics);
            } else {
                entity.remove::<WaterCaustics>();
            }
        }
    };
    let plain = scene.frames("underwater without caustics");
    // Rows of the wall above the surface (y from 1.3 down to 0.5) and one row below it.
    let above = scene.screen(Vec3::new(0., 1.3, -6.)).y
        ..scene.screen(Vec3::new(0., 0.5, -6.)).y;
    let below = scene.screen(Vec3::new(0., -2., -6.)).y;
    let below = below..below + 1;
    let columns = 16..EXTENT - 16;
    let row_spread = |frame: &[Vec3]| {
        variance(region(frame, columns.clone(), below.clone()).map(|(_, c)| c))
    };

    caustics(&mut scene, true);
    let lit = scene.frames("underwater with caustics");
    for ((view, plain), (_, lit)) in plain.iter().zip(&lit) {
        let (spread, lit_spread) = (row_spread(plain), row_spread(lit));
        assert!(
            lit_spread > 2. * spread + 1e-6,
            "{view}: row variance {spread} without caustics, {lit_spread} with"
        );
        let change = max_change(plain, lit, columns.clone(), above.clone());
        assert!(change < 0.01, "{view}: wall above water changed {change}");
    }

    scene.app.insert_resource(DayTime {
        ticks: 0,
        advance: false,
    });
    let night = scene.frames("underwater caustics at night");
    caustics(&mut scene, false);
    let night_plain = scene.frames("underwater at night");
    let rows = 16..EXTENT - 16;
    for ((view, a), (_, b)) in night.iter().zip(&night_plain) {
        let change = max_change(a, b, columns.clone(), rows.clone());
        assert!(change < 0.01, "{view}: caustics at night changed {change}");
    }
}
