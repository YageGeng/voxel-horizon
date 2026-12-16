//! Avatars loaded from the model folder: the saved choice at startup, swapping models, and
//! what happens when a model cannot be loaded.

#[path = "../common/mod.rs"]
mod common;
mod wildlife;

use std::fs;
use std::path::Path;

use bevy::prelude::*;
use common::{listed, settle};
use voxel_avatar::{AvatarLibrary, AvatarRoot, FirstPersonGrip};
use voxel_ui::GameSettings;

/// A player app wearing the saved model `model`, reading models from `dir`.
fn app(dir: &Path, model: &str) -> App {
    let mut app = common::avatar_app(dir);
    app.world_mut().resource_mut::<GameSettings>().avatar.model =
        model.to_owned();
    app
}

/// The names of the worn avatars' models.
fn worn(app: &mut App) -> Vec<String> {
    let world = app.world_mut();
    world
        .query::<&AvatarRoot>()
        .iter(world)
        .map(|root| root.pack().metadata.name.clone())
        .collect()
}

/// The saved model is worn at startup.
#[test]
fn startup_loads_the_saved_model() {
    let dir = common::avatar_models("startup");
    let mut app = app(&dir, "copy");
    settle(&mut app);
    assert_eq!(worn(&mut app), ["Copy"]);
}

/// The normal wearing path reports the render rate even when the virtual animation clock is paused.
#[test]
fn avatar_events_read_the_real_frame_rate() {
    use bevy::time::TimeUpdateStrategy;
    use std::time::Duration;

    let dir = common::avatar_models("render-clock");
    let scripts = dir.join("copy/functions");
    fs::create_dir_all(&scripts).unwrap();
    fs::write(
        scripts.join("clock@player_update.molang"),
        "v.rate = ysm.fps; v.sim = q.delta_time;",
    )
    .unwrap();
    let mut app = app(&dir, "copy");
    settle(&mut app);
    app.insert_resource(TimeUpdateStrategy::ManualDuration(
        Duration::from_millis(20),
    ));
    app.world_mut().resource_mut::<Time<Virtual>>().pause();
    app.update();
    let world = app.world_mut();
    let avatar = world.query::<&AvatarRoot>().single(world).unwrap();
    assert_eq!(avatar.animator().variable("v.sim"), Some(0.));
    assert!(
        (avatar.animator().variable("v.rate").unwrap() - 50.).abs() < 0.001
    );
}

/// A saved model that is gone gives way to the default model, which is then saved.
#[test]
fn missing_saved_model_falls_back_to_default() {
    let dir = common::avatar_models("missing");
    let mut app = app(&dir, "gone");
    settle(&mut app);
    assert_eq!(worn(&mut app), ["Default"]);
    let settings = app.world().resource::<GameSettings>();
    assert_eq!(settings.avatar.model, "default");
}

/// Choosing another model replaces the avatar, body and first-person arms alike.
#[test]
fn request_swaps_the_avatar() {
    let dir = common::avatar_models("swap");
    let mut app = app(&dir, "default");
    settle(&mut app);
    assert_eq!(worn(&mut app), ["Default"]);
    assert!(
        app.world_mut()
            .resource_mut::<AvatarLibrary>()
            .request("copy")
    );
    settle(&mut app);
    assert_eq!(worn(&mut app), ["Copy"]);
    let world = app.world_mut();
    let grips = world
        .query_filtered::<(), With<FirstPersonGrip>>()
        .iter(world)
        .count();
    assert_eq!(grips, 2, "one first-person grip per hand");
    let settings = app.world().resource::<GameSettings>();
    assert_eq!(settings.avatar.model, "copy");
}

/// Of two choices made while loading, the later one is worn.
#[test]
fn later_choice_wins() {
    let dir = common::avatar_models("later");
    let mut app = app(&dir, "default");
    settle(&mut app);
    let mut library = app.world_mut().resource_mut::<AvatarLibrary>();
    assert!(library.request("copy"));
    assert!(library.request("default"));
    for _ in 0..60 {
        app.update();
    }
    settle(&mut app);
    assert_eq!(worn(&mut app), ["Default"]);
    let settings = app.world().resource::<GameSettings>();
    assert_eq!(settings.avatar.model, "default");
}

/// A model that cannot be read is refused and the current one stays.
#[test]
fn broken_model_keeps_the_current() {
    let dir = common::avatar_models("broken");
    let mut app = app(&dir, "default");
    settle(&mut app);
    let mut library = app.world_mut().resource_mut::<AvatarLibrary>();
    assert!(!library.request("bad"));
    assert!(library.error().is_some());
    settle(&mut app);
    assert_eq!(worn(&mut app), ["Default"]);
}

/// A model whose files go missing after the scan fails to load and the current one stays.
#[test]
fn failed_load_keeps_the_current() {
    let dir = common::avatar_models("failed");
    let mut app = app(&dir, "default");
    settle(&mut app);
    fs::remove_file(dir.join("copy/models/main.json"))
        .expect("removes the model file");
    assert!(
        app.world_mut()
            .resource_mut::<AvatarLibrary>()
            .request("copy")
    );
    settle(&mut app);
    assert_eq!(worn(&mut app), ["Default"]);
    let library = app.world().resource::<AvatarLibrary>();
    let (id, _) = library.error().expect("reported");
    assert_eq!(id, "copy");
}

/// The new avatar starts from its main animation, not the old one's extra animation.
#[test]
fn swapping_drops_the_extra() {
    let dir = common::avatar_models("extra");
    let mut app = app(&dir, "default");
    settle(&mut app);
    let world = app.world_mut();
    let mut root = world
        .query::<&mut AvatarRoot>()
        .single_mut(world)
        .expect("one avatar");
    assert!(root.animator_mut().play_extra("extra1"));
    app.update();
    assert!(
        app.world_mut()
            .resource_mut::<AvatarLibrary>()
            .request("copy")
    );
    settle(&mut app);
    let world = app.world_mut();
    let root = world
        .query::<&AvatarRoot>()
        .single(world)
        .expect("one avatar");
    assert_eq!(root.animator().extra_playing(), None);
}

/// Listing the models runs off the main thread; the list updates once it is done.
#[test]
fn rescanning_runs_in_the_background() {
    let dir = common::avatar_models("rescan");
    let mut app = app(&dir, "default");
    settle(&mut app);
    common::copy_dir(&dir.join("copy"), &dir.join("later"));
    let mut library = app.world_mut().resource_mut::<AvatarLibrary>();
    library.rescan("en_us");
    assert!(library.scanning(), "the scan has not finished in the call");
    assert!(!library.entries().iter().any(|entry| entry.id == "later"));
    listed(&mut app);
    let library = app.world().resource::<AvatarLibrary>();
    assert!(library.entries().iter().any(|entry| entry.id == "later"));
}

/// A loaded embedded clip reaches the spatial mixer once per named instance and follows its model root.
#[test]
fn model_sound_reaches_the_spatial_mixer() {
    use voxel_audio::VoxelAudioPlugin;
    use voxel_ysm::molang::Program;

    let dir = common::avatar_models("sound");
    let sounds = dir.join("copy/sounds");
    fs::create_dir(&sounds).unwrap();
    fs::write(
        sounds.join("问候 A.ogg"),
        include_bytes!("../../../voxel-assets/tests/fixtures/audio/tone.ogg"),
    )
    .unwrap();
    fs::write(sounds.join("broken.ogg"), b"bad").unwrap();
    let mut app = app(&dir, "default");
    // Attach the audible pack to a remote wearer displaced from the listener.
    let remote = app
        .world_mut()
        .spawn((
            voxel_player::Player,
            voxel_avatar::AvatarAppearance {
                model: "copy".into(),
                texture: String::new(),
            },
            Transform::from_xyz(4., 0., 3.),
            Visibility::Inherited,
        ))
        .id();
    app.init_asset::<AudioSource>()
        .add_plugins(VoxelAudioPlugin);
    app.finish();
    app.cleanup();
    settle(&mut app);
    let world = app.world_mut();
    let (owner, _, mut root) = world
        .query::<(Entity, &ChildOf, &mut AvatarRoot)>()
        .iter_mut(world)
        .find(|(_, parent, _)| parent.parent() == remote)
        .expect("remote model");
    assert_eq!(root.pack().metadata.name, "Copy");
    let program = Program::compile(
        "ysm.play_sound(1,'broken'); ysm.play_sound(2,'问候 A',6); ysm.play_sound(2,'问候 A',6);",
        &mut root.pack().layout.clone(),
        &mut Default::default(),
    ).unwrap();
    root.animator_mut().run(&program);
    app.update();
    let world = app.world_mut();
    let (voice, parent) = world
        .query_filtered::<(Entity, &ChildOf), With<PlaybackSettings>>()
        .single(world)
        .unwrap();
    assert_eq!(parent.parent(), owner);
    assert_eq!(
        world
            .get::<GlobalTransform>(voice)
            .expect("emitter")
            .translation(),
        world
            .get::<GlobalTransform>(remote)
            .expect("wearer")
            .translation()
    );
    // A normal appearance swap retires the old root and its active voices together.
    world
        .entity_mut(remote)
        .insert(voxel_avatar::AvatarAppearance::default());
    settle(&mut app);
    assert!(app.world().get_entity(owner).is_err());
    assert!(app.world().get_entity(voice).is_err());
}

/// A full avatar rejects new voices while allowing named restarts and stops to reuse its slots.
#[test]
fn avatar_voice_budget_keeps_named_controls_working() {
    use voxel_audio::VoxelAudioPlugin;
    use voxel_ysm::molang::Program;

    let dir = common::avatar_models("voice-budget");
    let sounds = dir.join("copy/sounds");
    fs::create_dir(&sounds).unwrap();
    fs::write(
        sounds.join("tone.ogg"),
        include_bytes!("../../../voxel-assets/tests/fixtures/audio/tone.ogg"),
    )
    .unwrap();
    let mut app = app(&dir, "copy");
    app.init_asset::<AudioSource>()
        .add_plugins(VoxelAudioPlugin);
    app.finish();
    app.cleanup();
    settle(&mut app);
    let world = app.world_mut();
    let mut root = world.query::<&mut AvatarRoot>().single_mut(world).unwrap();
    let program = Program::compile(
        "ysm.play_sound(1,'tone',6,0.25); ysm.play_sound(2,'tone',6,0.25);
         loop(48,{ysm.play_sound(0,'tone',6);});
         ysm.play_sound(1,'tone',7,0.5); ysm.stop_sound(2,1); ysm.play_sound(3,'tone',6,0.75);",
        &mut root.pack().layout.clone(), &mut Default::default(),
    ).unwrap();
    root.animator_mut().run(&program);
    app.update();
    let world = app.world_mut();
    let mut gains: Vec<_> = world
        .query::<&PlaybackSettings>()
        .iter(world)
        .map(|settings| settings.volume.to_linear())
        .collect();
    gains.sort_by(f32::total_cmp);
    let mut expected = vec![1.; 32];
    expected[0] = 0.5;
    expected[1] = 0.75;
    assert_eq!(gains, expected);
}

/// The first successful contact owns its cue for 120 ms, in both playback directions.
#[test]
fn movement_cues_are_shared_with_the_wearer_only_after_success() {
    use voxel_player::{MovementCue, MovementSounds};
    use voxel_ysm::molang::Program;

    let dir = common::avatar_models("movement-sound");
    let sounds = dir.join("copy/sounds");
    fs::create_dir(&sounds).unwrap();
    for name in ["footstep_01", "land", "voice"] {
        fs::write(
            sounds.join(format!("{name}.ogg")),
            include_bytes!(
                "../../../voxel-assets/tests/fixtures/audio/tone.ogg"
            ),
        )
        .unwrap();
    }
    let mut app = app(&dir, "copy");
    app.init_asset::<AudioSource>()
        .add_plugins(voxel_audio::VoxelAudioPlugin);
    app.finish();
    app.cleanup();
    settle(&mut app);
    let play = |app: &mut App, text: &str| {
        let world = app.world_mut();
        let mut root =
            world.query::<&mut AvatarRoot>().single_mut(world).unwrap();
        let program = Program::compile(
            text,
            &mut root.pack().layout.clone(),
            &mut Default::default(),
        )
        .unwrap();
        root.animator_mut().run(&program);
        app.update();
    };
    // The missing clip must leave the default effect eligible on the same frame.
    play(&mut app, "ysm.play_sound(0,'step');");
    let world = app.world_mut();
    let now = world.resource::<Time<Real>>().elapsed();
    let mut wearer = world
        .query::<&mut MovementSounds>()
        .single_mut(world)
        .unwrap();
    assert!(!wearer.recent(MovementCue::Step, now));
    wearer.record(MovementCue::Step, now);
    play(
        &mut app,
        "ysm.play_sound(0,'footstep_01'); ysm.play_sound(0,'land'); ysm.play_sound(0,'voice');",
    );
    let world = app.world_mut();
    assert_eq!(world.query::<&PlaybackSettings>().iter(world).count(), 2);
    let now = world.resource::<Time<Real>>().elapsed();
    let wearer = world.query::<&MovementSounds>().single(world).unwrap();
    assert!(wearer.recent(MovementCue::Land, now));
    assert!(!wearer.recent(
        MovementCue::Land,
        now + std::time::Duration::from_millis(120)
    ));
    for _ in 0..8 {
        app.update();
    }
    play(&mut app, "ysm.play_sound(0,'footstep_01');");
    let world = app.world_mut();
    let now = world.resource::<Time<Real>>().elapsed();
    assert!(
        world
            .query::<&MovementSounds>()
            .single(world)
            .unwrap()
            .recent(MovementCue::Step, now)
    );
}
