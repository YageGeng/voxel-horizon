//! Window size, spectator hand-over, settling and capture shared by the examples that
//! photograph the real game.
use std::path::PathBuf;

use bevy::{
    ecs::system::{ScheduleSystem, SystemParam},
    prelude::*,
    render::view::screenshot::{Screenshot, save_to_disk},
    window::PrimaryWindow,
};
use voxel_avatar::HidePlayerAvatar;
use voxel_core::{DayTime, GameState, WorldSeed};
use voxel_game::GamePlugin;
use voxel_player::{PlayerSet, SpectatorCamera};
use voxel_render::ShaderProfile;
use voxel_scene::{HorizonCoverage, StreamingQueues};
use voxel_world::{FluidTicks, StreamingAnchor, StreamingConfig};

/// Work that can still change the view, including water between two scheduled ticks.
#[derive(SystemParam, typed_builder::TypedBuilder)]
pub struct PhotoScene<'w, 's> {
    pub queues: StreamingQueues<'w, 's>,
    horizon: Res<'w, HorizonCoverage>,
    fluids: Res<'w, FluidTicks>,
    // Inspect the actual streaming eye after hand-over, even if the requested pose moved.
    camera: Query<
        'w,
        's,
        &'static Transform,
        (With<SpectatorCamera>, With<StreamingAnchor>),
    >,
}

/// Waits for streaming and exposure to settle before each screenshot and exits after the last.
#[derive(Resource)]
pub struct Photographer {
    /// Directory every screenshot is written to.
    output: PathBuf,
    /// Consecutive frames with generation, meshes, the horizon and nearby water settled.
    settled: u32,
}

impl Photographer {
    /// Use the same terrain for real landscapes and elevated test fixtures.
    const SEED: i32 = 20_261_128;
    /// Ignore distant currents at the streaming border, which can wait on unloaded terrain.
    const FLUID_RADIUS: u32 = 64;
    /// Physical size of every screenshot, independent of monitor scaling.
    const RESOLUTION: (u32, u32) = (1920, 1080);
    /// Idle frames before a capture, long enough for eye adaptation to finish.
    const SETTLE_FRAMES: u32 = 32;
    /// Frames the final screenshot is given to reach the disk before the app exits.
    const EXIT_FRAMES: u32 = 20;

    /// Run the shared game, spectator and capture schedule with the example's resources.
    pub fn run<P, C>(
        output: PathBuf,
        prepare: impl IntoScheduleConfigs<ScheduleSystem, P>,
        capture: impl IntoScheduleConfigs<ScheduleSystem, C>,
        configure: impl FnOnce(&mut App),
    ) -> AppExit {
        if let Err(error) = std::fs::create_dir_all(&output) {
            eprintln!("cannot create {}: {error}", output.display());
            return AppExit::error();
        }
        let mut app = App::new();
        app.add_plugins(GamePlugin)
            .insert_resource(ShaderProfile::High.options())
            // The two raised stages fit in four chunks. Landscape routes widen this view.
            .insert_resource(
                StreamingConfig::builder()
                    .radius(4)
                    .max_in_flight(128)
                    .mesh_swaps_per_frame(96)
                    .build(),
            )
            .insert_resource(WorldSeed(Self::SEED))
            .insert_resource(DayTime {
                ticks: DayTime::TUNED,
                advance: false,
            })
            .insert_resource(HidePlayerAvatar)
            .insert_resource(Self { output, settled: 0 })
            .add_systems(Startup, Self::setup)
            .add_systems(
                Update,
                prepare
                    .before(PlayerSet::Input)
                    .run_if(in_state(GameState::InGame)),
            )
            .add_systems(
                PostUpdate,
                (Self::hide_ui, capture)
                    .run_if(in_state(GameState::InGame)),
            );
        configure(&mut app);
        app.run()
    }

    /// The path of the screenshot or sidecar file `name` in the output directory.
    pub fn path(&self, name: &str) -> PathBuf {
        self.output.join(name)
    }

    /// Fixes the window size so every screenshot shares a resolution.
    fn setup(mut window: Single<'_, '_, &mut Window, With<PrimaryWindow>>) {
        let (width, height) = Self::RESOLUTION;
        window.resolution.set_physical_resolution(width, height);
    }

    /// Hides the HUD so only the world is photographed.
    fn hide_ui(mut ui: Query<'_, '_, &mut Visibility, With<Node>>) {
        for mut visibility in &mut ui {
            visibility.set_if_neq(Visibility::Hidden);
        }
    }

    /// Presses F4 until the streaming spectator is active; returns whether it already is.
    pub fn spectate(keys: &mut ButtonInput<KeyCode>, active: bool) -> bool {
        if active {
            keys.release(KeyCode::F4);
        } else {
            keys.press(KeyCode::F4);
        }
        active
    }

    /// Restarts the settling count, for a view whose scene is not ready yet.
    pub fn hold(&mut self) {
        self.settled = 0;
    }

    /// Count exposure frames only once the active spectator's surroundings have settled.
    pub fn settled(&mut self, scene: &PhotoScene<'_, '_>) -> bool {
        let Ok(camera) = scene.camera.single() else {
            self.hold();
            return false;
        };
        let eye = camera.translation.floor().as_ivec3();
        if scene.horizon.pending != 0
            || scene.queues.generation() != (0, 0)
            || scene.queues.mesh() != (0, 0)
            || scene.fluids.pending_near(eye, Self::FLUID_RADIUS)
        {
            self.hold();
            return false;
        }
        self.settled += 1;
        self.settled >= Self::SETTLE_FRAMES
    }

    /// Saves the window as `<stem>.png` and starts settling for the next view.
    pub fn shoot(&mut self, commands: &mut Commands<'_, '_>, stem: &str) {
        let path = self.path(&format!("{stem}.png"));
        tracing::info!("capturing {}", path.display());
        commands
            .spawn(Screenshot::primary_window())
            .observe(save_to_disk(path));
        self.hold();
    }

    /// Exits once the final screenshot has had time to reach the disk.
    pub fn finish(&mut self, exit: &mut MessageWriter<'_, AppExit>) {
        self.settled += 1;
        if self.settled == Self::EXIT_FRAMES {
            tracing::info!(
                "all screenshots saved to {}",
                self.output.display()
            );
            exit.write(AppExit::Success);
        }
    }
}
