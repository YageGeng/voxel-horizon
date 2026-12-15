//! Photograph four real water pours from the same poses and animation phases on every run.
//! `cargo run --locked -p voxel-game --example waterfall -- <out-dir> [high|ultra|classic] [bench]`
//! Each pair is 150 ms apart. Only the sources and the stone beds are placed by the example.
//! Append `bench` for uncapped real-time playback and frame timings instead of screenshots.
#[path = "../common/photo.rs"]
mod photo;

use std::{path::PathBuf, time::Duration};

use bevy::{prelude::*, time::TimeUpdateStrategy};
use photo::{PhotoScene, Photographer};
use voxel_block::BlockId;
use voxel_player::SpectatorCamera;
use voxel_render::{ShaderOptions, ShaderProfile};
use voxel_world::{ReadVoxels, StreamingAnchor, StreamingStats, VoxelWorld};

/// Four independent beds with runoff toward positive X.
#[derive(Clone, Copy, PartialEq)]
enum Bed {
    Step,
    Pool,
    Channel,
    Slope,
}

impl Bed {
    const ALL: [Self; 4] = [Self::Step, Self::Pool, Self::Channel, Self::Slope];

    /// Put every lip on a chunk boundary, with room for seven blocks of runoff after landing.
    fn origin(self) -> IVec3 {
        IVec3::new((self as i32 - 1) * 32, 600, 0)
    }

    /// Height of the upper stone shelf above the receiving bed.
    fn height(self) -> i32 {
        match self {
            Self::Step => 1,
            Self::Pool => 3,
            Self::Channel => 2,
            Self::Slope => 5,
        }
    }

    /// Use a stable file name without rebuilding the camera transform during capture.
    fn name(self) -> &'static str {
        match self {
            Self::Step => "step",
            Self::Pool => "pool",
            Self::Channel => "channel",
            Self::Slope => "slope",
        }
    }

    /// Frame the upstream source, exposed pillar and downstream surface in one shot.
    fn view(self) -> Transform {
        let (focus, eye) = match self {
            Self::Step => (Vec3::new(0.6, 1.8, 0.5), Vec3::new(3.1, 2.5, 4.8)),
            Self::Pool => (Vec3::new(0.3, 3.0, 0.5), Vec3::new(4.6, 3.2, 5.8)),
            Self::Channel => {
                (Vec3::new(-0.5, 2.5, 0.5), Vec3::new(3.4, 5.0, 4.7))
            },
            Self::Slope => (Vec3::new(2.5, 3.6, 0.5), Vec3::new(4.1, 4.6, 8.2)),
        };
        let target = self.origin().as_vec3() + focus;
        Transform::from_translation(target + eye).looking_at(target, Vec3::Y)
    }

    /// Return the highest solid cell relative to the bed's origin at this column.
    fn floor(self, x: i32, z: i32) -> i32 {
        match (self, x, z) {
            // Close the channel behind the source while leaving a downstream exit.
            (Self::Channel, -7..=-1, -1 | 1) | (Self::Channel, -7, 0) => {
                self.height() + 1
            },
            (_, ..=-1, _) => self.height(),
            (Self::Slope, _, _) => (3 - x / 2).max(0),
            (Self::Pool, 0..=5, -3..=3) => 0,
            (Self::Pool, _, _) => 1,
            _ => 0,
        }
    }

    /// Construct the shelf, optional basin or channel, then pour from three blocks upstream.
    fn pour(
        self,
        world: &mut VoxelWorld<'_, '_>,
        stone: BlockId,
        water: BlockId,
    ) -> Result {
        let origin = self.origin();
        for x in -9..=14 {
            for z in -9..=9 {
                let floor = self.floor(x, z);
                for y in 0..=floor {
                    world.set_block(origin + IVec3::new(x, y, z), stone)?;
                }
                if self == Self::Pool && floor == 0 {
                    world.set_block(origin + IVec3::new(x, 1, z), water)?;
                }
            }
        }
        world
            .set_block(origin + IVec3::new(-3, self.height() + 1, 0), water)?;
        Ok(())
    }
}

/// The photo sequence advances only after a frame has been requested.
#[derive(Default, Resource)]
struct Waterfalls {
    poured: bool,
    frame: usize,
}

impl Waterfalls {
    /// The shipped flow strip advances by one frame per simulation step.
    const STEP: Duration = Duration::from_millis(50);
    /// Both strips have 32 frames. Still water holds each for two flow steps,
    /// so a single flow cycle can leave the pool half a cycle out of phase.
    const STRIP_FRAMES: u128 = 32;
    const STILL_FRAME_STEPS: u128 = 2;
    /// Capture each bed twice, with three fixed steps (150 ms) between shots.
    const PHASES: [u128; 2] = [0, 3];

    /// Keep both shots on the same bed before moving the spectator to the next one.
    fn bed(&self) -> Option<Bed> {
        Bed::ALL.get(self.frame / Self::PHASES.len()).copied()
    }

    /// Hand over to the spectator and wait until all four platforms fit in the loaded area.
    fn prepare(
        mut scene: ResMut<'_, Self>,
        mut world: Option<VoxelWorld<'_, '_>>,
        stats: Res<'_, StreamingStats>,
        mut keys: ResMut<'_, ButtonInput<KeyCode>>,
        mut camera: Query<
            '_,
            '_,
            (&mut Transform, Has<StreamingAnchor>),
            With<SpectatorCamera>,
        >,
    ) -> Result {
        let (Some(world), Ok((mut transform, active)), Some(bed)) =
            (world.as_mut(), camera.single_mut(), scene.bed())
        else {
            return Ok(());
        };
        if !stats.initial_done || !Photographer::spectate(&mut keys, active) {
            return Ok(());
        }
        *transform = bed.view();
        if scene.poured {
            return Ok(());
        }
        // Each platform touches just the four columns around its origin.
        if Bed::ALL.iter().any(|bed| {
            [
                IVec3::ZERO,
                IVec3::NEG_X,
                IVec3::NEG_Z,
                IVec3::new(-1, 0, -1),
            ]
            .iter()
            .any(|offset| world.block(bed.origin() + *offset).is_none())
        }) {
            return Ok(());
        }
        let registry = world.registry();
        let stone = registry.default_state(
            registry.block_by_name("stone").ok_or("missing stone")?,
        );
        let water = registry.default_state(
            registry.block_by_name("water").ok_or("missing water")?,
        );
        for bed in Bed::ALL {
            bed.pour(world, stone, water)?;
        }
        scene.poured = true;
        tracing::info!("poured all four waterfalls");
        Ok(())
    }

    /// Measure settled frames without GPU screenshot readbacks or a synthetic audio clock.
    fn measure(
        mut scene: ResMut<'_, Self>,
        mut photographer: ResMut<'_, Photographer>,
        photo: PhotoScene<'_, '_>,
        time: Res<'_, Time<Real>>,
        mut frames: Local<'_, Vec<Duration>>,
        mut exit: MessageWriter<'_, AppExit>,
    ) {
        let Some(bed) = scene.bed() else {
            exit.write(AppExit::Success);
            return;
        };
        if !scene.poured || !photographer.settled(&photo) {
            return;
        }
        frames.push(time.delta());
        if let Ok(sample) =
            <&mut [Duration; 720]>::try_from(frames.as_mut_slice())
        {
            let elapsed: Duration = sample.iter().sum();
            sample.sort_unstable();
            println!(
                "{} at {:?}, {} frames: {:.1} FPS, median {:.2} ms, P95 {:.2} ms",
                bed.name(),
                bed.view().translation,
                sample.len(),
                sample.len() as f64 / elapsed.as_secs_f64(),
                sample[359].as_secs_f64() * 1000.,
                sample[683].as_secs_f64() * 1000.,
            );
            frames.clear();
            scene.frame += Self::PHASES.len();
            photographer.hold();
        }
    }

    /// Wait for nearby ticks and mesh swaps once, then keep the pair exactly three steps apart.
    fn capture(
        mut scene: ResMut<'_, Self>,
        mut photographer: ResMut<'_, Photographer>,
        photo: PhotoScene<'_, '_>,
        time: Res<'_, Time>,
        mut commands: Commands<'_, '_>,
        mut exit: MessageWriter<'_, AppExit>,
    ) {
        let Some(bed) = scene.bed() else {
            photographer.finish(&mut exit);
            return;
        };
        // The common settling window already spans several fluid delays. Repeating
        // it between shots would skip the second phase of the current cycle.
        let shot = scene.frame % Self::PHASES.len();
        if !scene.poured || (shot == 0 && !photographer.settled(&photo)) {
            return;
        }
        // The reference pool starts halfway through its slower still-water loop.
        // Pin that half as well as the flow phase, independent of streaming time.
        let steps = time.elapsed().as_millis() / Self::STEP.as_millis();
        let cycle = Self::STRIP_FRAMES * Self::STILL_FRAME_STEPS;
        let phase = (steps + Self::STRIP_FRAMES) % cycle;
        if Self::PHASES.get(shot) == Some(&phase) {
            photographer
                .shoot(&mut commands, &format!("{}-{phase:02}", bed.name()));
            scene.frame += 1;
        }
    }
}

/// Keep the fixed sun in both modes and fix animation time only for the photo pairs.
fn main() -> AppExit {
    let mut args = std::env::args().skip(1);
    let output =
        PathBuf::from(args.next().unwrap_or_else(|| "target/waterfall".into()));
    let options = match args.next().as_deref() {
        None | Some("high") => ShaderProfile::High.options(),
        Some("ultra") => ShaderProfile::Ultra.options(),
        Some("classic") => ShaderOptions::classic(),
        Some(_) => {
            eprintln!("expected high, ultra or classic");
            return AppExit::error();
        },
    };
    match args.next().as_deref() {
        Some("bench") => Photographer::run(
            output,
            Waterfalls::prepare,
            Waterfalls::measure,
            |app| {
                // Present immediately so the virtual display refresh cannot hide audio costs.
                app.insert_resource(options)
                    .init_resource::<Waterfalls>()
                    .add_systems(
                        Startup,
                        |mut window: Single<'_, '_, &mut Window>| {
                            window.present_mode =
                                bevy::window::PresentMode::AutoNoVsync;
                        },
                    );
            },
        ),
        None => Photographer::run(
            output,
            Waterfalls::prepare,
            Waterfalls::capture,
            |app| {
                // Only the animation comparison needs a fixed clock.
                app.insert_resource(options)
                    .insert_resource(TimeUpdateStrategy::ManualDuration(
                        Waterfalls::STEP,
                    ))
                    .init_resource::<Waterfalls>();
            },
        ),
        Some(_) => {
            eprintln!("expected bench or no additional arguments");
            AppExit::error()
        },
    }
}
