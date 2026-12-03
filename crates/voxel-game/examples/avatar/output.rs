//! Acknowledges each scheduled framebuffer only after its PNG has been flushed.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::{self, BufWriter, Write},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use bevy::{
    image::ImageFormat,
    prelude::*,
    render::view::screenshot::{Screenshot, ScreenshotCaptured},
};

use super::{
    Frame,
    shoulders::{ProjectedReticle, ShoulderTour},
};

/// Mutually exclusive showcase scripts and their expected outputs.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum CaptureMode {
    Strikes,
    Frames,
    Shoulders,
}

/// The requested files and the distinct frames written during this run.
#[derive(Resource)]
pub(super) struct Output {
    files: BTreeMap<u16, PathBuf>,
    saved: BTreeSet<u16>,
    deadline: Instant,
}

impl Output {
    /// Names every framebuffer required by the selected input script.
    pub(super) fn new(dir: &Path, mode: CaptureMode) -> Self {
        let mut files = match mode {
            CaptureMode::Shoulders => ShoulderTour::SHOTS
                .into_iter()
                .map(|(f, name)| (f, dir.join(name)))
                .collect(),
            CaptureMode::Strikes | CaptureMode::Frames => BTreeMap::from([
                (55, dir.join("first-strike.png")),
                (Frame::REAR_STRIKE, dir.join("walking-strike.png")),
            ]),
        };
        if mode == CaptureMode::Frames {
            files.extend((24..=90).step_by(3).enumerate().map(
                |(index, frame)| {
                    (frame, dir.join(format!("pose-{index:02}.png")))
                },
            ));
        }
        Self {
            files,
            saved: BTreeSet::new(),
            deadline: Instant::now() + Duration::from_secs(120),
        }
    }

    /// Registers one GPU readback for a scheduled frame and reports any conversion or I/O error.
    pub(super) fn request(
        &self,
        commands: &mut Commands<'_, '_>,
        frame: u16,
        reticle: Option<ProjectedReticle>,
    ) {
        let Some(path) = self.files.get(&frame).cloned() else {
            return;
        };
        commands.spawn(Screenshot::primary_window()).observe(
            move |mut event: On<'_, '_, ScreenshotCaptured>,
                  mut output: ResMut<'_, Self>,
                  mut exit: MessageWriter<'_, AppExit>| {
                // This screenshot entity has one consumer. Move its pixels into the encoder.
                let image = std::mem::take(&mut event.image);
                let validation = match reticle {
                    Some(reticle) => reticle.validate(&image),
                    None => Frame(frame).validate(&image),
                };
                match validation.and_then(|()| Self::write(&path, image)) {
                    Ok(()) => {
                        output.saved.insert(frame);
                        tracing::info!(
                            "saved avatar screenshot {}",
                            path.display()
                        );
                    }
                    Err(err) => {
                        tracing::error!(
                            "invalid or unwritable avatar screenshot {}: {err}",
                            path.display()
                        );
                        exit.write(AppExit::error());
                    }
                }
            },
        );
    }

    /// Writes an opaque screenshot and propagates errors from the final buffered write.
    fn write(path: &Path, image: Image) -> io::Result<()> {
        let png = ImageFormat::Png
            .as_image_crate_format()
            .ok_or_else(|| io::Error::other("PNG encoder unavailable"))?;
        let mut pixels = image.try_into_dynamic().map_err(io::Error::other)?;
        // The window alpha can encode HDR brightness. Force opacity in place for the saved PNG.
        let rgba = pixels.as_mut_rgba8().ok_or_else(|| {
            io::Error::other("expected an 8-bit RGBA window capture")
        })?;
        for pixel in rgba.pixels_mut() {
            pixel.0[3] = 255;
        }
        let mut file = BufWriter::new(File::create(path)?);
        pixels.write_to(&mut file, png).map_err(io::Error::other)?;
        file.flush()
    }

    /// Waits for every current-run write, verifies the files still exist, and bounds all waiting.
    pub(super) fn finish(
        output: Res<'_, Self>,
        frame: Option<Res<'_, Frame>>,
        mut exit: ResMut<'_, Messages<AppExit>>,
    ) {
        if Instant::now() >= output.deadline {
            let missing: Vec<_> = output
                .files
                .iter()
                .filter(|(frame, _)| !output.saved.contains(frame))
                .map(|(_, path)| path)
                .collect();
            tracing::error!(
                "avatar showcase timed out waiting for frame {:?}, unwritten PNGs {missing:?}",
                frame.map(|frame| frame.0)
            );
            exit.write(AppExit::error());
            return;
        }
        if frame.is_none_or(|frame| frame.0 < Frame::END)
            || output.saved.len() != output.files.len()
        {
            // Closing the last window also requests success, even with readbacks still in flight.
            if exit.get_cursor().read(&exit).any(AppExit::is_success) {
                tracing::error!(
                    "avatar showcase ended early with {} of {} screenshots written",
                    output.saved.len(),
                    output.files.len()
                );
                exit.write(AppExit::error());
            }
            return;
        }
        for path in output.files.values() {
            if !path
                .metadata()
                .is_ok_and(|meta| meta.is_file() && meta.len() > 0)
            {
                tracing::error!(
                    "avatar screenshot missing or empty at {}",
                    path.display()
                );
                exit.write(AppExit::error());
                return;
            }
        }
        tracing::info!(
            "verified all {} avatar screenshots",
            output.files.len()
        );
        exit.write(AppExit::Success);
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use crate::{Capture, HandSwing, PlayerView, Target};

    use super::*;

    /// Runs the scenario's capture systems without opening a window or initializing a GPU.
    struct Probe {
        app: App,
        directory: PathBuf,
    }

    impl Probe {
        /// Starts the real capture systems at the frame before a selected input or readback.
        fn new(name: &str, frame: u16, frames: bool) -> Self {
            let directory = std::env::temp_dir()
                .join(format!("voxel-avatar-{name}-{}", std::process::id()));
            fs::create_dir(&directory).expect("create capture fixture");
            let mut app = App::new();
            app.init_resource::<ButtonInput<KeyCode>>()
                .init_resource::<ButtonInput<MouseButton>>()
                .init_resource::<Target>()
                .init_resource::<HandSwing>()
                .init_resource::<PlayerView>()
                .init_resource::<Time<Virtual>>()
                .insert_resource(Output::new(
                    &directory,
                    if frames {
                        CaptureMode::Frames
                    } else {
                        CaptureMode::Strikes
                    },
                ))
                .insert_resource(Frame(frame))
                .add_systems(Update, Frame::advance)
                .add_systems(Last, (Capture::observe, Output::finish).chain());
            Self { app, directory }
        }

        /// A dark head against a light wall with a clear central sight window.
        fn rear_image() -> Image {
            let mut image = Image::default();
            image.resize(bevy::render::render_resource::Extent3d {
                width: 200,
                height: 200,
                depth_or_array_layers: 1,
            });
            for y in 96..=104 {
                for x in 70u32..=130 {
                    let color = if (7..=12).contains(&x.abs_diff(100)) {
                        Color::BLACK
                    } else {
                        Color::WHITE
                    };
                    image.set_color_at(x, y, color).unwrap();
                }
            }
            image
        }

        /// Delivers one simulated GPU event to the real PNG writer without a graphics adapter.
        fn deliver(&mut self, frame: u16) {
            let world = self.app.world_mut();
            world.resource_scope(|world, output: Mut<'_, Output>| {
                output.request(&mut world.commands(), frame, None);
            });
            world.flush();
            let entity = world
                .query_filtered::<Entity, With<Screenshot>>()
                .single(world)
                .expect("a scheduled frame must request a screenshot");
            let image = if frame == Frame::REAR_STRIKE {
                Self::rear_image()
            } else {
                Image::default()
            };
            world.trigger(ScreenshotCaptured { entity, image });
            world.despawn(entity);
        }
    }

    impl Drop for Probe {
        /// Removes the artifacts from this test even when a regression trips an assertion.
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.directory);
        }
    }

    /// Existing files cannot acknowledge GPU callbacks that never arrived for this run.
    #[test]
    fn stale_files_do_not_finish_the_scenario() {
        let mut probe = Probe::new("stale", 104, false);
        for file in ["first-strike.png", "walking-strike.png"] {
            fs::write(probe.directory.join(file), b"old capture").unwrap();
        }
        probe.app.update();
        assert_eq!(probe.app.should_exit(), None);
    }

    /// An early window-close success cannot bypass the output checks for this run.
    #[test]
    fn early_window_exit_fails_without_outputs() {
        let mut probe = Probe::new("early-exit", 104, false);
        probe.app.world_mut().write_message(AppExit::Success);
        probe.app.update();
        assert_eq!(probe.app.should_exit(), Some(AppExit::error()));
    }

    /// A directory at a sequence PNG's path must make the process report a write failure.
    #[test]
    fn failed_frame_write_exits_with_error() {
        let mut probe = Probe::new("write-failure", 23, true);
        fs::create_dir(probe.directory.join("pose-00.png")).unwrap();
        probe.app.update();
        let world = probe.app.world_mut();
        let entity = world
            .query_filtered::<Entity, With<Screenshot>>()
            .single(world)
            .expect("frame 24 requested its screenshot");
        world.trigger(ScreenshotCaptured {
            entity,
            image: Image::default(),
        });
        assert_eq!(probe.app.should_exit(), Some(AppExit::error()));
    }

    /// The last of 23 sequence samples can arrive after the input schedule ends.
    #[test]
    fn waits_for_late_pose_and_writes_all_pngs() {
        let mut probe = Probe::new("late", 104, true);
        probe.deliver(55);
        probe.deliver(76);
        for frame in (24..90).step_by(3) {
            probe.deliver(frame);
        }
        probe.app.update();
        assert_eq!(probe.app.should_exit(), None);
        probe.deliver(90);
        probe.app.update();
        assert_eq!(probe.app.should_exit(), Some(AppExit::Success));
        let paths: Vec<_> = fs::read_dir(&probe.directory)
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(paths.len(), 25);
        for path in paths {
            assert!(
                fs::read(path.path())
                    .unwrap()
                    .starts_with(b"\x89PNG\r\n\x1a\n")
            );
        }
    }

    /// A successful callback cannot hide that a previously saved keyframe was removed.
    #[test]
    fn missing_written_keyframe_fails_final_check() {
        let mut probe = Probe::new("missing", 104, false);
        probe.deliver(55);
        probe.deliver(76);
        fs::remove_file(probe.directory.join("first-strike.png")).unwrap();
        probe.app.update();
        assert_eq!(probe.app.should_exit(), Some(AppExit::error()));
    }

    /// Neither an opaque head nor a missing model can pass the fixed rear-camera capture.
    #[test]
    fn rear_keyframe_requires_both_visible_wall_and_surrounding_skin() {
        for color in [Color::BLACK, Color::WHITE] {
            let mut image = Probe::rear_image();
            Frame(Frame::REAR_STRIKE).validate(&image).unwrap();
            for y in 96..=104 {
                for x in 88..=112 {
                    image.set_color_at(x, y, color).unwrap();
                }
            }
            assert!(Frame(Frame::REAR_STRIKE).validate(&image).is_err());
        }
    }

    /// A missing GPU event is bounded by wall time even when simulated gameplay has finished.
    #[test]
    fn missed_readback_exits_with_error_at_deadline() {
        let mut probe = Probe::new("deadline", 104, false);
        probe.deliver(55);
        probe.app.world_mut().resource_mut::<Output>().deadline =
            Instant::now();
        probe.app.update();
        assert_eq!(probe.app.should_exit(), Some(AppExit::error()));
    }
}
