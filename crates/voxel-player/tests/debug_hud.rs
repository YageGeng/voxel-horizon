//! The debug overlay follows the live player and throttles text layout.

mod common;

use bevy::input::ButtonState;
use bevy::input::keyboard::{Key, KeyboardInput};
use bevy::prelude::*;
use voxel_world::{ChunkPlanner, StreamingConfig, StreamingStats};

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
        .find(|t| t.starts_with("Frame"))
        .map(|t| t.0.clone())
}

/// Opening and reopening refresh immediately, while visible counters update four times per second.
#[test]
fn f3_shows_player_chunk_and_refreshes_live_queues() {
    let mut app = common::player_app(true);
    app.init_resource::<ChunkPlanner>()
        .init_resource::<StreamingConfig>()
        .insert_resource(StreamingStats::builder().queued(7).build());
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
    // At this seed and frequency, (-101, 0) is forest and (-100, 0) is plains.
    let mut app =
        common::player_app_with_settings(true, common::registry(), |config| {
            config.seed = 20_261_128;
            config.biome_frequency = 0.0015;
        });
    app.init_resource::<ChunkPlanner>()
        .init_resource::<StreamingConfig>()
        .init_resource::<StreamingStats>();
    common::place_player(&mut app, Vec3::new(-100.5, 5.0, 0.5));
    press(&mut app, KeyCode::F3, Key::F3);
    let first = overlay(&mut app).expect("visible F3 panel");
    assert!(first.lines().any(|line| line == "Biome  Forest"), "{first}");

    common::place_player(&mut app, Vec3::new(-99.5, 5.0, 0.5));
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
    let mut app = common::player_app(true);
    app.init_resource::<ChunkPlanner>()
        .init_resource::<StreamingConfig>()
        .init_resource::<StreamingStats>()
        .init_resource::<UiScale>()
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
