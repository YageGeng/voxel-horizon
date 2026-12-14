//! The debug overlay follows the live player and throttles text layout.

mod common;

use bevy::input::ButtonState;
use bevy::input::keyboard::{Key, KeyboardInput};
use bevy::prelude::*;
use voxel_ui::GameSettings;
use voxel_world::{ChunkPlanner, StreamingConfig, StreamingStats};

/// Keep the initial language independent of the test runner's desktop locale.
fn debug_app() -> App {
    let mut app = common::player_app(true);
    app.world_mut().resource_mut::<GameSettings>().language = "en_us".into();
    app.init_resource::<ChunkPlanner>()
        .init_resource::<StreamingConfig>()
        .init_resource::<StreamingStats>();
    app
}

/// Sends a physical function-key press through Bevy's input plugin.
fn press(app: &mut App, key_code: KeyCode, logical_key: Key) {
    for state in [ButtonState::Pressed, ButtonState::Released] {
        app.world_mut().write_message(KeyboardInput {
            key_code,
            logical_key: logical_key.clone(),
            state,
            text: None,
            repeat: false,
            window: Entity::PLACEHOLDER,
        });
        app.update();
    }
}

/// Reads exactly the same text a player sees in the HUD.
fn overlay(app: &mut App) -> Option<String> {
    let world = app.world_mut();
    world
        .query::<&Text>()
        .iter(world)
        .find(|t| t.starts_with("Frame") || t.starts_with("帧耗时"))
        .map(|t| t.0.clone())
}

/// Opening and reopening refresh immediately, while visible counters update four times per second.
#[test]
fn f3_shows_player_chunk_and_refreshes_live_queues() {
    let mut app = debug_app();
    app.world_mut().resource_mut::<StreamingStats>().queued = 7;
    common::place_player(&mut app, Vec3::new(-0.5, 5.0, -32.5));
    assert!(overlay(&mut app).is_none());
    press(&mut app, KeyCode::F3, Key::F3);
    let first = overlay(&mut app).expect("visible F3 panel");
    assert!(first.contains("Player chunk  -1, 0, -2"), "{first}");
    assert!(first.contains("Chunks loaded  2"), "{first}");
    assert!(first.contains("Generation  7 queued, 0 running"), "{first}");
    assert!(first.contains("Mesh  0 queued, 0 running"), "{first}");
    app.world_mut().resource_mut::<StreamingStats>().queued = 3;
    app.update();
    assert_eq!(overlay(&mut app).as_ref(), Some(&first));
    for _ in 0..16 {
        app.update();
    }
    assert!(overlay(&mut app).expect("panel").contains("3 queued"));
    press(&mut app, KeyCode::F3, Key::F3);
    assert!(overlay(&mut app).is_none());
    app.world_mut().resource_mut::<StreamingStats>().queued = 9;
    press(&mut app, KeyCode::F3, Key::F3);
    assert!(
        overlay(&mut app)
            .expect("reopened panel")
            .contains("9 queued")
    );
}

/// A biome boundary can cross two adjacent columns inside the same negative-coordinate chunk.
#[test]
fn f3_tracks_the_biome_within_a_chunk() {
    let mut app = debug_app();
    // Exercise the real mirror path with a known boundary and a cold local generator.
    let key = IVec2::new(-12, -16);
    let cells = std::array::from_fn(|i| {
        if i % 32 < 15 {
            voxel_chunk::Biome::Desert
        } else {
            voxel_chunk::Biome::Plains
        }
    });
    let map = &mut app.world_mut().resource_mut::<voxel_world::ChunkMap>().0;
    map.insert(
        voxel_chunk::ChunkPos(IVec3::new(key.x, 0, key.y)),
        Entity::PLACEHOLDER,
    );
    map.set_biomes(
        key,
        // The HUD and the GPU consume the same classification data.
        std::sync::Arc::new(voxel_chunk::BiomeTile { cells }),
    );
    common::place_player(&mut app, Vec3::new(-369.5, 5.0, -499.5));
    press(&mut app, KeyCode::F3, Key::F3);
    let first = overlay(&mut app).expect("visible F3 panel");
    assert!(first.lines().any(|line| line == "Biome  Desert"), "{first}");

    common::place_player(&mut app, Vec3::new(-368.5, 5.0, -499.5));
    for _ in 0..16 {
        app.update();
    }
    let next = overlay(&mut app).expect("visible F3 panel");
    assert!(next.lines().any(|line| line == "Biome  Plains"), "{next}");
}

/// The visible F3 label follows the active camera in both directions across F4 switches.
#[test]
fn debug_overlay_targets_the_camera_that_draws_the_frame() {
    use bevy::app::HierarchyPropagatePlugin;
    use bevy::ui::{
        ComputedUiTargetCamera, UiScale, update::propagate_ui_target_cameras,
    };
    let mut app = debug_app();
    app.init_resource::<UiScale>()
        .add_plugins(HierarchyPropagatePlugin::<ComputedUiTargetCamera>::new(
            PostUpdate,
        ))
        // The render crate decides which camera draws the interface, before UI propagation.
        .add_systems(
            Update,
            (
                voxel_render::ScaledFrame::assign_ui_camera,
                propagate_ui_target_cameras,
            )
                .chain()
                .after(voxel_player::PlayerSet::Input),
        );
    press(&mut app, KeyCode::F3, Key::F3);
    for switching in [false, true, true] {
        if switching {
            press(&mut app, KeyCode::F4, Key::F4);
        }
        let world = app.world_mut();
        let (_, target) = world
            .query::<(&Text, &ComputedUiTargetCamera)>()
            .iter(world)
            .find(|(label, _)| label.starts_with("Frame"))
            .expect("visible F3 label");
        let camera = world
            .get::<Camera>(target.get().expect("label camera"))
            .expect("camera");
        assert!(camera.is_active, "the F3 label targets an inactive camera");
    }
}

/// Show measured weather and the published coverage without streaming anything.
#[test]
fn f3_separates_shelter_from_forecast_and_wraps_the_day() {
    use voxel_core::{DayTime, Weather};
    use voxel_render::WeatherFrame;
    use voxel_scene::HorizonCoverage;
    let mut app = debug_app();
    app.insert_resource(DayTime {
        ticks: 2 * DayTime::DAY - 1,
        advance: false,
    })
    .insert_resource(
        WeatherFrame::builder()
            .air(Weather {
                cloud: 0.75,
                rain: 0.25,
                wind: Vec2::new(-2., 3.),
            })
            .drift(Vec2::ZERO)
            .snowy(true)
            .exposed(false)
            .flash(0.)
            .build(),
    )
    .insert_resource(HorizonCoverage {
        distance: 1024.,
        pending: 7,
    });
    press(&mut app, KeyCode::F3, Key::F3);
    let screen = overlay(&mut app).expect("F3 opened");
    assert!(screen.contains("Biome  —"), "{screen}");
    for line in [
        "Day 2  23:59",
        "Fixed 30 Hz",
        "Snow  Cloud 75%  Snow 25%  Sheltered",
        "Wind  X -2.0  Z +3.0 blocks/s",
        "Horizon  1024 blocks, 7 tiles pending",
    ] {
        assert!(screen.contains(line), "{screen}");
    }
    app.world_mut().resource_mut::<GameSettings>().language = "zh_cn".into();
    app.update();
    let screen = overlay(&mut app).expect("Chinese F3");
    assert!(screen.contains("生物群系  —"), "{screen}");
    assert!(
        screen.contains("下雪  云量 75%  雪量 25%  有遮挡"),
        "{screen}"
    );
}

/// Language changes bypass the 250 ms cadence even with a visible, already sampled panel.
#[test]
fn f3_switches_languages_in_place_including_environment_and_queues() {
    use voxel_chunk::{Biome, BiomeTile};
    use voxel_core::{DayTime, WeatherKind};
    use voxel_render::WeatherFrame;
    use voxel_scene::{HorizonCoverage, SectionCensus};

    let mut app = debug_app();
    common::place_player(&mut app, Vec3::new(4.5, 4., 2.5));
    app.world_mut()
        .resource_mut::<voxel_world::ChunkMap>()
        .0
        .set_biomes(
            IVec2::ZERO,
            std::sync::Arc::new(BiomeTile {
                cells: [Biome::MixedForest; BiomeTile::CELLS],
            }),
        );
    app.insert_resource(DayTime {
        ticks: DayTime::DAY,
        advance: false,
    })
    .insert_resource(
        WeatherFrame::builder()
            .air(WeatherKind::Storm.into())
            .drift(Vec2::ZERO)
            .snowy(false)
            .exposed(true)
            .flash(0.)
            .build(),
    )
    .insert_resource(HorizonCoverage {
        distance: 1024.,
        pending: 7,
    });
    app.world_mut().resource_mut::<StreamingStats>().queued = 5;
    press(&mut app, KeyCode::F3, Key::F3);
    let before = overlay(&mut app).expect("English F3");
    assert!(before.contains("Biome  "), "{before}");
    assert!(
        before.contains("Storm  Cloud 100%  Rain 100%  Open"),
        "{before}"
    );

    app.insert_resource(SectionCensus {
        sections: [12, 8],
        triangles: [520, 420],
        sampled: true,
    });
    app.world_mut().resource_mut::<GameSettings>().language = "zh_cn".into();
    app.update();
    let zh = overlay(&mut app).expect("Chinese F3");
    for text in [
        "帧耗时",
        "玩家区块  0, 0, 0",
        "生物群系  混交林",
        "第 2 天  00:00",
        "太阳刻",
        "固定更新 30 Hz",
        "风暴  云量 100%  雨量 100%  露天",
        "风速  X +24.0  Z -10.0 格/秒",
        "远景  1024 格，7 个地块待处理",
        "已加载区块  2",
        "区块生成  排队 5，运行中 0",
        "网格构建  排队 0，运行中 0",
        "地形  已绘制 420 个三角形（视锥内 520 个），8 个区块",
    ] {
        assert!(zh.contains(text), "missing {text} in {zh}");
    }
    assert!(!zh.contains("%s"));
    app.world_mut().resource_mut::<GameSettings>().language = "en_us".into();
    app.update();
    let en = overlay(&mut app).expect("back to English");
    assert!(en.contains("Biome  Mixed Forest"), "{en}");
    assert!(!en.contains("风暴"));
}

/// Follow a published strip of all biomes and every forecast category across language changes.
#[test]
fn f3_localizes_all_biomes_and_weather_without_debug_identifiers() {
    use voxel_chunk::{Biome, BiomeTile};
    use voxel_core::WeatherKind;
    use voxel_render::WeatherFrame;

    let mut app = debug_app();
    let mut cells = [Biome::Plains; BiomeTile::CELLS];
    cells[..Biome::ALL.len()].copy_from_slice(&Biome::ALL);
    app.world_mut()
        .resource_mut::<voxel_world::ChunkMap>()
        .0
        .set_biomes(IVec2::ZERO, std::sync::Arc::new(BiomeTile { cells }));
    app.insert_resource(bevy::time::TimeUpdateStrategy::ManualDuration(
        std::time::Duration::from_millis(250),
    ));
    press(&mut app, KeyCode::F3, Key::F3);
    let forecasts = [
        (WeatherKind::Clear, "Clear", "晴朗"),
        (WeatherKind::Cloudy, "Cloudy", "多云"),
        (WeatherKind::Rain, "Rain", "下雨"),
        (WeatherKind::Storm, "Storm", "风暴"),
    ];
    let mut translated = std::collections::HashSet::new();
    for (column, (kind, english, chinese)) in
        (0..Biome::ALL.len()).zip(forecasts.into_iter().cycle())
    {
        common::place_player(&mut app, Vec3::new(column as f32 + 0.5, 1., 0.5));
        app.insert_resource(
            WeatherFrame::builder()
                .air(kind.into())
                .drift(Vec2::ZERO)
                .snowy(false)
                .exposed(true)
                .flash(0.)
                .build(),
        );
        for (locale, label, forecast) in [
            ("en_us", "Biome  ", english),
            ("zh_cn", "生物群系  ", chinese),
        ] {
            app.world_mut().resource_mut::<GameSettings>().language =
                locale.into();
            app.update();
            let display = overlay(&mut app).expect("visible debug panel");
            let name = display
                .lines()
                .find_map(|line| line.strip_prefix(label))
                .expect("biome name");
            assert!(
                !name.is_empty() && name != "—" && !name.contains('.'),
                "{display}"
            );
            assert_eq!(name.is_ascii(), locale == "en_us", "{display}");
            assert!(
                translated.insert(name.to_owned()),
                "duplicate biome name: {name}"
            );
            assert!(
                display.lines().any(|line| line.starts_with(forecast)),
                "{display}"
            );
        }
    }
}
