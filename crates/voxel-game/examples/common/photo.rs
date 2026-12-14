//! Window size, spectator hand-over, settling and capture shared by the examples that
//! photograph the real game.
use std::path::PathBuf;

use bevy::{
    prelude::*,
    render::view::screenshot::{Screenshot, save_to_disk},
    window::PrimaryWindow,
};
use voxel_scene::{HorizonCoverage, StreamingQueues};

/// Waits for streaming and exposure to settle before each screenshot and exits after the last.
#[derive(Resource)]
pub struct Photographer {
    /// Directory every screenshot is written to.
    output: PathBuf,
    /// Consecutive frames with no streaming, meshing or horizon work left.
    settled: u32,
}

impl Photographer {
    /// Physical size of every screenshot, independent of monitor scaling.
    const RESOLUTION: (u32, u32) = (1920, 1080);
    /// Idle frames before a capture, long enough for eye adaptation to finish.
    const SETTLE_FRAMES: u32 = 32;
    /// Frames the final screenshot is given to reach the disk before the app exits.
    const EXIT_FRAMES: u32 = 20;

    /// Writes screenshots into `output`.
    pub fn new(output: PathBuf) -> Self {
        Self { output, settled: 0 }
    }

    /// The path of the screenshot or sidecar file `name` in the output directory.
    pub fn path(&self, name: &str) -> PathBuf {
        self.output.join(name)
    }

    /// Fixes the window size so every screenshot shares a resolution.
    pub fn setup(mut window: Single<'_, '_, &mut Window, With<PrimaryWindow>>) {
        let (width, height) = Self::RESOLUTION;
        window.resolution.set_physical_resolution(width, height);
    }

    /// Hides the HUD so only the world is photographed.
    pub fn hide_ui(mut ui: Query<'_, '_, &mut Visibility, With<Node>>) {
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

    /// Counts an idle frame and returns whether the view has been idle long enough to shoot.
    pub fn settled(
        &mut self,
        queues: &StreamingQueues<'_, '_>,
        horizon: &HorizonCoverage,
    ) -> bool {
        if horizon.pending != 0
            || queues.generation() != (0, 0)
            || queues.mesh() != (0, 0)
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
