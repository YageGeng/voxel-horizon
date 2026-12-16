//! Offscreen UI readback. The real hotbar, pickup feed and minimap share one Bevy camera.

use bevy::{
    app::PluginsState,
    camera::RenderTarget,
    diagnostic::DiagnosticsStore,
    prelude::*,
    render::{
        RenderPlugin,
        diagnostic::RenderDiagnosticsPlugin,
        pipelined_rendering::PipelinedRenderingPlugin,
        render_resource::{TextureFormat, TextureUsages},
        view::screenshot::{Screenshot, ScreenshotCaptured},
    },
    time::TimeUpdateStrategy,
    window::ExitCondition,
    winit::WinitPlugin,
};
use std::{
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};
use voxel_assets::{Blocks, Items, VoxelAssetsPlugin};
use voxel_block::BlockId;
use voxel_chunk::{Biome, BiomeTile, Chunk, ChunkPos};
use voxel_core::{AnimalKind, GameState};
use voxel_player::{
    AnimalTarget, ExploredMap, Inventory, ItemStack, LocalPlayer,
    MapProjection, Pickup, Player, VoxelPlayerPlugin,
};
use voxel_world::{ChunkData, ChunkMap, RemoteWorld};

struct Hud {
    app: App,
    target: Handle<Image>,
}

/// Reference texels and two GPU frames with identical layout, with and without the icons.
struct IconReadback<'a> {
    source: &'a Image,
    frame: &'a Image,
    background: &'a Image,
}

impl IconReadback<'_> {
    /// At an exact nearest-neighbor tie, accept a clear texel only over the measured background.
    fn matches(&self, pixel: UVec2, lo: UVec2, hi: UVec2) -> bool {
        let got = self.frame.get_color_at(pixel.x, pixel.y).expect("GPU icon");
        for u in lo.x..=hi.x {
            for v in lo.y..=hi.y {
                let expected = self
                    .source
                    .get_color_at(u, v)
                    .expect("icon texel")
                    .to_srgba();
                if expected.alpha == 0. {
                    if got
                        == self
                            .background
                            .get_color_at(pixel.x, pixel.y)
                            .expect("widget background")
                    {
                        return true;
                    }
                } else if expected.alpha >= 0.98 {
                    let delta = expected.to_vec3() - got.to_srgba().to_vec3();
                    if delta.abs().max_element() < 0.035 {
                        return true;
                    }
                }
            }
        }
        false
    }

    /// Keep the reference coverage fixed and check that a one-pixel shift still fails.
    fn check(&self, size: Vec2, center: Vec2) -> f32 {
        let origin = (center - size * 0.5).round().as_uvec2();
        let mut matched = 0;
        let mut shifted = 0;
        let mut opaque = 0;
        for y in 0..size.as_uvec2().y {
            for x in 0..size.as_uvec2().x {
                let point = UVec2::new(x, y);
                let uv = (point.as_vec2() + 0.5) / size
                    * self.source.size().as_vec2();
                // The canonical upper texel defines the same sample set on every adapter.
                let hi = uv.as_uvec2();
                if self
                    .source
                    .get_color_at(hi.x, hi.y)
                    .expect("icon texel")
                    .alpha()
                    < 0.98
                {
                    continue;
                }
                // Only exact boundaries admit a second texel on the corresponding axis.
                let lo = uv.map(f32::next_down).as_uvec2();
                let pixel = origin + point;
                opaque += 1;
                matched += usize::from(self.matches(pixel, lo, hi));
                shifted += usize::from(self.matches(pixel + UVec2::X, lo, hi));
            }
        }
        eprintln!(
            "GPU icon size={size:?} matching opaque pixels={matched}/{opaque} shifted={shifted}/{opaque}"
        );
        let passes = |count: usize| count as f32 / opaque as f32 > 0.8;
        assert!(passes(matched));
        assert!(!passes(shifted), "a one-pixel displacement went undetected");
        opaque as f32 / (size.x * size.y)
    }
}

impl Hud {
    /// Load shipped icons without a window backend, audio device, or terrain generator.
    fn new() -> Self {
        let mut app = App::new();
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
                    synchronous_pipeline_compilation: true,
                    ..default()
                })
                .disable::<WinitPlugin>()
                .disable::<PipelinedRenderingPlugin>()
                .disable::<bevy::audio::AudioPlugin>(),
        )
        .add_plugins((
            RenderDiagnosticsPlugin,
            VoxelAssetsPlugin,
            voxel_ui::SettingsUi,
            VoxelPlayerPlugin,
        ))
        .insert_resource(RemoteWorld)
        .init_resource::<ChunkMap>()
        .insert_resource(TimeUpdateStrategy::ManualDuration(
            Duration::from_millis(17),
        ))
        .add_systems(
            Update,
            (|mut map: MapProjection<'_, '_>| map.advance(|_| Some(0)))
                .run_if(in_state(GameState::InGame)),
        );
        let limit = Instant::now() + Duration::from_secs(60);
        while app.plugins_state() == PluginsState::Adding {
            assert!(Instant::now() < limit, "renderer startup timed out");
            bevy::tasks::tick_global_task_pools_on_main_thread();
        }
        app.finish();
        app.cleanup();
        let mut texture = Image::new_target_texture(
            960,
            720,
            TextureFormat::Rgba8UnormSrgb,
            None,
        );
        texture.texture_descriptor.usage |= TextureUsages::COPY_SRC;
        let target =
            app.world_mut().resource_mut::<Assets<Image>>().add(texture);
        app.world_mut().spawn((
            Camera2d,
            Msaa::Off,
            IsDefaultUiCamera,
            RenderTarget::Image(target.clone().into()),
        ));
        while *app.world().resource::<State<GameState>>().get()
            != GameState::InGame
        {
            assert!(Instant::now() < limit, "content loading timed out");
            app.update();
        }
        Self { app, target }
    }

    /// Cover all overscan edges with distinct northwest, northeast, southwest and southeast hosts.
    fn quadrants(&mut self) {
        let world = self.app.world_mut();
        let registry = &world.resource::<Blocks>().0;
        let colors = ["sand", "stone", "snow", "oak_planks"].map(|name| {
            registry.default_state(
                registry.block_by_name(name).expect("map material"),
            )
        });
        let sky = Arc::new(Chunk::Uniform(BlockId::AIR));
        // A one-block-wide raised crossing must remain continuous at fractional UI scale.
        let water = registry
            .default_state(registry.block_by_name("water").expect("water"));
        let deck = registry
            .default_state(registry.block_by_name("oak_planks").expect("wood"));
        let crossing = Arc::new(Chunk::from_fn(|p| match p.as_ivec3() {
            IVec3 { y: 0, .. } => water,
            IVec3 { y: 1, z: 8, .. } => deck,
            _ => BlockId::AIR,
        }));
        let biomes = Arc::new(BiomeTile {
            cells: [Biome::Plains; BiomeTile::CELLS],
        });
        for z in -4..4 {
            for x in -4..4 {
                let key = IVec2::new(x, z);
                let index = usize::from(x >= 0) + 2 * usize::from(z >= 0);
                let floor = Arc::new(Chunk::Uniform(
                    *colors.get(index).expect("quadrant"),
                ));
                for y in ChunkPos::MIN_Y..ChunkPos::MAX_Y {
                    let layer = if (x, y, z) == (0, 0, -2) {
                        &crossing
                    } else if y < 0 {
                        &floor
                    } else {
                        &sky
                    };
                    let entity = world.spawn(ChunkData(Arc::clone(layer))).id();
                    world
                        .resource_mut::<ChunkMap>()
                        .0
                        .insert(ChunkPos(IVec3::new(x, y, z)), entity);
                }
                world
                    .resource_mut::<ChunkMap>()
                    .0
                    .set_biomes(key, Arc::clone(&biomes));
                world.resource_mut::<ExploredMap>().install(key, 0);
            }
        }
        let item = world
            .resource::<Items>()
            .0
            .by_name(&"horizon:oak_log".parse().expect("name"))
            .expect("log");
        let mut bag = Inventory::default();
        bag.collect_one(item);
        world.spawn((
            Player,
            LocalPlayer,
            bag,
            Transform::default(),
            Visibility::default(),
        ));
        for _ in 0..90 {
            self.app.update();
        }
        self.app
            .world_mut()
            .write_message(Pickup::from((ItemStack::new(item, 1), 1)));
    }

    /// Read one complete GPU frame after asset changes and layout have reached the render world.
    fn capture(&mut self) -> Image {
        for _ in 0..8 {
            self.app.update();
        }
        let (tx, rx) = mpsc::channel();
        self.app
            .world_mut()
            .spawn(Screenshot::image(self.target.clone()))
            .observe(move |shot: On<'_, '_, ScreenshotCaptured>| {
                tx.send(shot.image.clone()).expect("readback receiver");
            });
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            self.app.update();
            if let Ok(image) = rx.try_recv() {
                return image;
            }
            assert!(Instant::now() < deadline, "HUD readback timed out");
        }
    }

    /// Compare the rendered icons with their texels and the actual background at transparent ties.
    fn check_icons(&mut self, frame: &Image) {
        let world = self.app.world_mut();
        let mut widgets = Vec::new();
        for (id, image, node, pose, parent, name, visibility) in world
            .query::<(
                Entity,
                &ImageNode,
                &ComputedNode,
                &UiGlobalTransform,
                &ChildOf,
                Option<&Name>,
                &Visibility,
            )>()
            .iter(world)
        {
            if node.size().x > 0.
                && (name.is_some_and(|n| n.as_str() == "Pickup icon")
                    || world
                        .get::<Name>(parent.parent())
                        .is_some_and(|n| n.as_str() == "Hotbar slot 1"))
            {
                widgets.push((
                    image.image.clone(),
                    node.size(),
                    pose.translation,
                    id,
                    *visibility,
                ));
            }
        }
        let widgets: [_; 2] = widgets.try_into().expect("one icon per widget");
        let [(first, ..), (second, ..)] = &widgets;
        assert_eq!(first, second);
        // Visibility keeps the widget geometry intact for the background readback.
        for &(_, _, _, id, _) in &widgets {
            world.entity_mut(id).insert(Visibility::Hidden);
        }
        let background = self.capture();
        let world = self.app.world_mut();
        for &(_, _, _, id, visibility) in &widgets {
            world.entity_mut(id).insert(visibility);
        }
        let readback = IconReadback {
            source: world.resource::<Assets<Image>>().get(first).expect("icon"),
            frame,
            background: &background,
        };
        let [a, b] =
            widgets.map(|(_, size, center, ..)| readback.check(size, center));
        assert!((a - b).abs() < 0.08);
    }

    /// Check edge clipping, player priority and stable overlap after a remote animal leaves.
    fn check_wildlife(&mut self, bare: &Image) {
        let [edge, center_animal, fox, heron] = [
            (1, AnimalKind::Hazelcurl, -96., 0.),
            (2, AnimalKind::Sailbuck, 0., 0.),
            (3, AnimalKind::Hazelcurl, 18., 18.),
            (4, AnimalKind::Reedheron, 19., 18.),
        ]
        .map(|(id, kind, x, z)| {
            self.app
                .world_mut()
                .spawn((
                    AnimalTarget {
                        id,
                        kind,
                        full: false,
                    },
                    Transform::from_xyz(x, 0., z),
                    Visibility::Inherited,
                ))
                .id()
        });
        let marked = self.capture();
        let changed = |x, y| {
            bare.get_color_at(x, y).expect("bare map pixel")
                != marked.get_color_at(x, y).expect("marked map pixel")
        };
        let mut inside = 0;
        let mut center = 0;
        for y in 107..123 {
            for x in 741..757 {
                if changed(x, y) {
                    assert!(x >= 749, "icon escaped its clip at {x},{y}");
                    inside += 1;
                }
                // The same 16-pixel footprint at the map center includes an opaque arrow.
                let cx = x + 96;
                if changed(cx, y) {
                    assert!(
                        !(844..846).contains(&cx) || !(114..116).contains(&y),
                        "animal occluded the player dot"
                    );
                    center += 1;
                }
            }
        }
        assert!(
            inside > 8 && center > 8,
            "missing wildlife pixels: {inside}, {center}"
        );
        eprintln!(
            "GPU wildlife changed pixels at clipped edge={inside}, behind arrow={center}"
        );
        // The first departure may move the last replica in the ECS query, never on the map.
        self.app.world_mut().despawn(edge);
        let fewer = self.capture();
        let mut overlap = 0;
        for y in 125..141 {
            for x in 855..872 {
                overlap += usize::from(changed(x, y));
                assert_eq!(
                    marked.get_color_at(x, y).expect("original overlap"),
                    fewer.get_color_at(x, y).expect("surviving overlap"),
                    "overlap changed at {x},{y}"
                );
            }
        }
        assert!(overlap > 8, "overlapping icons were not rendered");
        eprintln!(
            "GPU wildlife overlap pixels={overlap} unchanged after departure"
        );
        for animal in [center_animal, fox, heron] {
            self.app.world_mut().despawn(animal);
        }
    }

    /// Compare UI pass timestamps with just the map subtree toggled, excluding warm-up.
    fn measure(&mut self, display: Display) {
        let world = self.app.world_mut();
        let mut root = world.query::<(&Name, &mut Node)>();
        root.iter_mut(world)
            .find(|(n, _)| n.as_str() == "Explored minimap")
            .expect("frame")
            .1
            .display = display;
        let mut previous = None;
        let mut samples = Vec::new();
        // Timestamp readbacks can coalesce while the GPU is busy. Keep equal sample counts.
        for _ in 0..1200 {
            self.app.update();
            let ui = self
                .app
                .world()
                .resource::<DiagnosticsStore>()
                .iter()
                .find(|d| d.path().as_str().ends_with("ui/elapsed_gpu"))
                .and_then(|d| d.measurement());
            if let Some(point) = ui
                && previous != Some(point.time)
            {
                samples.push(point.value);
                previous = Some(point.time);
            }
            if samples.len() == 360 {
                break;
            }
        }
        if samples.len() >= 300 {
            let timed = samples.get_mut(60..).expect("warmup complete");
            timed.sort_by(f64::total_cmp);
            eprintln!(
                "GPU UI {display:?} n={} median={:.5}ms p95={:.5}ms",
                timed.len(),
                timed.get(timed.len() / 2).expect("median"),
                timed.get(timed.len() * 95 / 100).expect("p95")
            );
        } else {
            eprintln!("UI timestamps unavailable, {} samples", samples.len());
        }
    }
}

/// Even without a GPU, distinguish a valid transparent tie from a missing or miscolored icon.
#[test]
fn transparent_tie_requires_the_exact_widget_background() {
    // A transparent texel borders an opaque white one above a black widget.
    let mut source =
        Image::new_target_texture(2, 1, TextureFormat::Rgba8UnormSrgb, None);
    source.set_color_at(1, 0, Color::WHITE).unwrap();
    let mut background = Image::default();
    background.set_color_at(0, 0, Color::BLACK).unwrap();
    let matches = |frame: &Image, lo| {
        IconReadback {
            source: &source,
            frame,
            background: &background,
        }
        .matches(UVec2::ZERO, lo, UVec2::X)
    };
    assert!(matches(&background, UVec2::ZERO));
    assert!(!matches(&background, UVec2::X));
    let mut frame = Image::default();
    assert!(matches(&frame, UVec2::ZERO));
    // A single channel step is inside the opaque tolerance but must fail the background check.
    frame.set_color_at(0, 0, Color::srgb_u8(1, 0, 0)).unwrap();
    assert!(!matches(&frame, UVec2::ZERO));
}

/// Compare all four edge colors and the actual icon readbacks at native UI scale.
#[test]
#[ignore = "requires an offscreen graphics adapter"]
fn pickup_icons_and_north_up_map() {
    let mut hud = Hud::new();
    hud.quadrants();
    let image = hud.capture();
    for (x, z, rgb) in [
        (749, 19, [207, 183, 127]),
        (940, 19, [135, 131, 124]),
        (749, 210, [219, 227, 220]),
        (940, 210, [179, 133, 85]),
    ] {
        let [r, g, b, _] =
            image.get_color_at(x, z).unwrap().to_srgba().to_u8_array();
        assert!(
            [r, g, b]
                .into_iter()
                .zip(rgb)
                .all(|(a, b)| a.abs_diff(b) <= 1),
            "wrong map corner at {x},{z}: {r},{g},{b}"
        );
    }
    // Extra readbacks must not expire the pickup's merge window or fade the reference scene.
    let clock = std::mem::replace(
        &mut *hud.app.world_mut().resource_mut::<TimeUpdateStrategy>(),
        TimeUpdateStrategy::ManualDuration(Duration::ZERO),
    );
    hud.check_icons(&image);
    hud.check_wildlife(&image);
    hud.app.insert_resource(clock);
    // A pack can supply arbitrarily long names. Keep the count and shorten only whole glyphs.
    let world = hud.app.world_mut();
    world.resource_mut::<voxel_assets::Translations>().merge(
        &"horizon:zh_cn".parse().unwrap(),
        [("block.horizon.oak_log".to_owned(), "橡树原木".repeat(32))].into(),
    );
    world.resource_mut::<voxel_ui::GameSettings>().language = "zh_cn".into();
    let item = world
        .resource::<Items>()
        .0
        .by_name(&"horizon:oak_log".parse().unwrap())
        .unwrap();
    world.write_message(Pickup::from((ItemStack::new(item, 1), 255)));
    for _ in 0..8 {
        hud.app.update();
    }
    let world = hud.app.world_mut();
    let label = world
        .query::<(&Name, &Text)>()
        .iter(world)
        .find(|(name, text)| {
            name.as_str() == "Pickup text" && text.starts_with("+256 ")
        })
        .unwrap()
        .1;
    assert!(
        label.ends_with('…') && label.len() < 100,
        "long name: {label:?}"
    );
    // Exercise the compact 144-pixel viewport at fractional DPI without a display backend.
    let mut window = Window::default();
    window.resolution.set_physical_resolution(960, 720);
    let window = world.spawn((window, bevy::window::PrimaryWindow)).id();
    world.resource_mut::<UiScale>().0 = 1.25;
    let scaled = hud.capture();
    for (x, z, rgb) in [
        (758, 26, [207, 183, 127]),
        (934, 26, [135, 131, 124]),
        (758, 201, [219, 227, 220]),
        (934, 201, [179, 133, 85]),
    ] {
        let [r, g, b, _] =
            scaled.get_color_at(x, z).unwrap().to_srgba().to_u8_array();
        assert!(
            [r, g, b]
                .into_iter()
                .zip(rgb)
                .all(|(a, b)| a.abs_diff(b) <= 1),
            "scaled map corner at {x},{z}: {r},{g},{b}"
        );
    }
    // In both sizes the deck is a warm stripe between two blue rows.
    for frame in [&image, &scaled] {
        for x in 851..871 {
            let mut wood = 0;
            for y in 56..68 {
                let [r, _, b, _] =
                    frame.get_color_at(x, y).unwrap().to_srgba().to_u8_array();
                if r > b && r > 150 {
                    wood += 1;
                } else {
                    assert!(b > r, "expected river at {x},{y}");
                }
            }
            assert!((1..=3).contains(&wood), "broken deck at x={x}");
        }
    }
    hud.app.world_mut().despawn(window);
    hud.app.world_mut().resource_mut::<UiScale>().0 = 1.;
    // Let the pickup expire before timing the same hotbar with and without the minimap.
    for _ in 0..180 {
        hud.app.update();
    }
    for display in [Display::None, Display::Flex] {
        hud.measure(display);
    }
}
